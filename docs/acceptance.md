# Acceptance

What has been demonstrated, and how to reproduce it. Anything not listed here
hasn't been demonstrated.

## Source only: Metro 0.7.7 release preparation

These are local source checks from 2026-12-18, not a publication record.
They cover the [draft notes](released-0.7.7.md): project instructions and
project skills, skill commands, the security fixes, the desktop and web app
look changes and CI on GitHub-hosted Linux runners.

### Local gate (2026-12-18, local)

- With Rust 1.98.1, `cargo fmt --all -- --check` passed, and
  `cargo clippy -D warnings` passed on `metro-server`, `metro-runner`,
  `metro-runner-ext` and `metro-connector`. `metro-desktop` wasn't built
  locally (`libasound2-dev` isn't installed here); CI builds it.
- `cargo test` on `metro-server`, `metro-runner`, `metro-runner-ext` and
  `metro-connector` passed 1,820 tests (0 failed, 3 ignored) before the
  last server review fixes; after them, `metro-server` alone passed 1,170.
- Desktop: `nsh test` passed 1,503 of 1,503. The Title Case label guard
  (`node --experimental-strip-types dev/check-settings-labels.mjs`)
  checked 1,946 labels.
- E2e: `smoke`, `threads`, `shell`, `folders`, `chat_runner`,
  `messaging`, `meta_agent`, `tasks` and `web_search` passed. No other
  e2e scripts were run for this record.
- Two reviews passed after fixes: Opus 5.5 first, then Gemini 4 Neon in
  place of Astra 6.2, because OpenAI models were unreachable (the
  owner's choice).
- Not verified: the Windows build of the connector's `cfg(windows)` code
  for the built-in runner's folder identity check (no MinGW toolchain
  here; it wasn't compiled), and the real-Docker gate
  ([`docker_gate.py`](../tests/e2e/docker_gate.py)) with folder paths
  containing commas.

### Release candidate

- The 0.7.7 workspace and NSH manifest versions agree.
  `cargo update -w --offline` changed only the ten workspace crate
  versions in `Cargo.lock`; `python3 -B packaging/release_policy.py
  version` passed (`version=0.7.7`, `prerelease=false`).
- A locked debug build of `metro-server`, `metro-runner`,
  `metro-connector` and `metro-tui` succeeded.
- `packaging/package.py` no longer lists `src/ui/messageDelete.tsx` as an
  icon module: its Delete button now uses the toolbar's icon button, whose
  `trash.svg` import in `chatControls.tsx` keeps the glyph in the bundle
  and its notice. `shellcheck -s sh packaging/*.sh` and the packaging
  tests passed (`python3 -B -m unittest discover` in `packaging`,
  `packaging/release-signatures` and `packaging/windows-signing`; the
  PowerShell tests skipped without `pwsh`).
- The NSH 0.6.1 web build (`nsh package App.tsx --target web`) and
  `packaging/package.py web-notices` succeeded.
- The web app browser test (`tests/e2e/webapp.browser-test.mjs`, with the
  local debug `metro-server` and `metro-runner` and that web build) ran in
  `mcr.microsoft.com/playwright:v1.58.2-noble`, because this host's
  Chromium hangs headless: 9 of 12 checks passed. Three failed: the Tasks
  inspector check (timed out waiting for a real background task), **Remember
  on This Browser** (token not remembered) and the refused-token check (a
  page script error). The same three failed with a web build of the
  unchanged `2807511` app against the same binaries and test, so this
  local run gives no result for them; CI runs this test against the
  server image.
- `cargo test --locked -p metro-server --lib metro_docs` first failed 1 of
  22: with the 0.7.7 draft notes bundled instead of the 0.7.6 notes,
  "agent can't see my files" no longer ranked
  `library#agents-search-as-the-person-who-asked` in the top 8. The
  sections that outranked it included the new project section of
  `docs/runner.md`, not the draft notes. Fixed by `b7231ca`, which rewords
  that section to use "file", "files" and "agents" less, without
  dropping facts; the test is unchanged. After it,
  `cargo test -p metro-server --lib metro_docs` passed 22 of 22.

## Source only: Metro 0.7.6 release preparation

These are local source checks from 2026-12-07, not a publication record.

### Scheduled Prompts naming (2026-12-07, SET-22, local)

This covers the source after Metro 0.7.5 that renames the scheduling
screen to **Scheduled Prompts** ([draft notes](released-0.7.6.md#scheduled-prompts-naming)),
with the fix commit `222c35f`. It isn't a release result.

- `nsh check` passed with NSH 0.6.1. The Settings label guard checked
  885 labels and 18 `SettingsPageLayout` call sites. Focused desktop
  suites passed: Discovery 7/7, RoutingSettings 13/13, Pages 53/53,
  Shell 24/24, Voice 23/23, Schedules 5/5.
- With Rust 1.98.1, `cargo fmt --all -- --check` and
  `cargo clippy --locked --workspace --all-targets -- -D warnings`
  passed, and a locked debug build of the five CI binaries succeeded.
  In a separate isolated review, `cargo test -p metro-server --lib
  schedules` passed 37 tests and `cargo test -p metro-server --lib
  pages::` passed 58.
- E2e: `schedules`, `pages` and `meta_agent` passed, including the
  updated assertion on the scheduled-prompt revocation notice. These
  e2e scripts, which this change doesn't touch, also passed: `smoke`,
  `threads`, `shell`, `folders`, `chat_runner`, `messaging`,
  `compaction`, `settings`, `device_connector`, `intelligence`,
  `library`, `attachments`, `web_search` and `agent_pages`. The
  updater fixture also passed in isolation
  (`tests/e2e/updates.py --timeout 120`, the `e2e-test-release` gate).
  Apart from these and the background-task and Docker runs listed here,
  no e2e scripts were run for this record. The
  background-task e2e passed in its legacy, paging, receipts and built-in
  modes. The `metro-tui` PTY check passed on retry.
- The Linux Docker server and runner images built locally from the same
  source. With binaries extracted from those images, the CI Docker
  task-network e2e passed.
- **Full desktop suite passed on retry.** The first full isolated NSH
  run didn't complete because the host disk filled up. After freeing
  space, a fresh isolated NSH 0.6.1 run with three workers passed: 106/106
  files, 1,445 tests passed, with 0 failures, errors or skips.
- **Full Rust workspace passed.** `cargo +1.98.1 test --locked
  --workspace` passed: 101 reported suites, 1,961 tests passed, 0 failed,
  4 ignored, including the `meta_agent` integration test.
  `METRO_SERVER_BIN` pointed at the locked build in the shared Cargo
  target. An earlier attempt had stopped when the disk filled up.
- **Browser screenshots.** NSH web builds of base `main` (`75c2082`) and
  of the revised source were each served by a real `metro-server` with
  an isolated database and the repository's `scripted_model.py`.
  Playwright drove Chromium headless shell 145 at 1280×800 in the light
  theme. Each run captured the sidebar and page with no scheduled prompts,
  and the create form. In both runs a scheduled prompt was dispatched
  and the scripted reply appeared in Chat. The four screenshots
  (`/tmp/opencode/metro-flows/flows-naming/{before,after}/scheduling-{empty,new}.png`)
  stay local and aren't in the repository. The same Playwright check
  also passed with the `metro-server` binary and web app taken from the
  locally built server image.
- The repository's stock CDP browser runners timed out locally, both
  for the web app (at `Page.navigate`, on the base and revised builds)
  and for `/admin`, so they give no result for this change. The
  Playwright checks above passed.

### Release candidate

- The 0.7.6 workspace and NSH manifest versions agree.
  `cargo update -w --offline` changed only the ten workspace crate
  versions in `Cargo.lock`; `python3 -B packaging/release_policy.py
  version` passed (`version=0.7.6`, `prerelease=false`).
- `cargo fmt --all -- --check`, `cargo test --locked -p metro-server
  --lib metro_docs` (22 passed, 0 failed), and the desktop Title Case
  label guard (`node --experimental-strip-types
  dev/check-settings-labels.mjs`: 1,911 labels across 258 app files;
  18 `SettingsPageLayout` pages) passed locally.
- Updated `packaging/test_ci_runner_routing.py` for the renamed
  `Check app labels and Settings layout` CI step (10 passed, 0 failed).
  CI runs the full desktop, Rust, container, web app browser and
  platform preview gates.

## Source only: Metro 0.7.5 PR 41 CI follow-up

- Compared the three unattributed file glyphs with the pinned
  `lucide-static` 1.84.0 and `@iconify-json/vscode-icons` 1.2.101 archives.
  None matched a complete upstream glyph. The replacements preserve
  Lucide `file-code.svg`'s path geometry and the exact VSCode Icons
  `file-type-json` and `default-folder` bodies. NSH 0.6.1 web
  `web-notices` and desktop notice staging both passed using real
  bundles. The ordinary packaging test reproduced all three missing
  attributions with the original notices.
- MinGW `cargo check --tests --target x86_64-pc-windows-gnu` passed for
  `metro-connector`, `metro-runner-ext`, `metro-desktop`, `metro-release`
  and `metro-server`. These checks don't cover native MSVC. The standalone
  `metro-runner` is Linux-only and isn't built in the Windows job.
- Wine passed all 63 `metro-runner-ext` tests after correcting two
  Unix-only fixture paths. The launcher passed 10 tests with one ignored,
  and the server's `desktop_local_runner`, `desktop_tools` and
  `desktop_runner` suites passed 3, 11 and 10 tests respectively.
  Wine couldn't create the junction for the junction regression test.
  Sign-in/DPAPI, Windows replace-while-open and the task exit-code test
  didn't pass under Wine. Wine's `cmd` also returned the unexpected exit
  code when given the compound command directly. Native Windows and macOS
  were not run; this is not a publication record.

On PR #41's next native CI attempt (`51ebefc`), the launcher, update and
rename fixtures, and sign-in and credential-storage fixtures passed. The
built-in task test stopped the job before the platform-report test and the
final native server integration step could run. The test used `USERNAME`
as a scrubbing probe even though it is now deliberately inherited.
With `USERNAME` defined, Wine's `cmd` reproduced exit 0 for the original
command. The corrected test probes a parent variable that is actually set
(`CARGO_MANIFEST_DIR`), groups the conditional, and checks `TERM`, exit 3
and task stop as before. The foreground test uses the same inherited-
variable probe. The production allowlist is unchanged.

With fresh MinGW test binaries, Wine passed the foreground shell suite
and the platform report. The background test passed its scrubbing,
`TERM`, and exit-3 assertions, then failed before Stop because the
`ping`-based long-task fixture exited instead of staying alive. The
three server integration suites from the blocked native step passed
under Wine (3 `desktop_local_runner`, 11 `desktop_tools`, 10
`desktop_runner`). Native CI still needs to verify the full Job Object
stop test, the platform report and those integration suites.

## Source only: Metro 0.7.5 final local gate

Final local verification on `fad7630`, before the release PR:

- Cargo formatting passed. Strict Clippy (`-D warnings`) and Cargo tests
  for the workspace excluding `metro-desktop` ran on `1ea31bc`: 1,933
  tests passed, 0 failed, and 3 were ignored. Only documentation and
  doc-comment changes merged between `1ea31bc` and `fad7630`.
  `metro-desktop` was not built locally because `libasound2-dev` was missing.
- `nsh check` passed, all 1,445 `nsh test` tests passed, and the Settings
  label check passed for 885 labels across 18 pages.
- Packaging ran 309 tests, with 23 skipped and no failures.
- `smoke.py`, `threads.py`, `shell.py`, `folders.py`, and `tasks.py`
  passed; the tasks run used a 120-second deadline. `chat_runner.py`
  expired once at its then-default 30 seconds, then passed three of
  three runs with `--timeout 120`, taking about 35 seconds per run.
- The real-Docker gate passed on the merged code. See the
  [Docker gate record](#source-only-metro-075-chat-runner-docker-gate)
  for its coverage and limits.

This is a local source record, not a publication or CI result.

## Source only: Metro 0.7.5 Chat runner Docker gate

The folders lane reported five passing runs of the opt-in
[`docker_gate.py`](../tests/e2e/docker_gate.py): three before the Chat
default-folder change and two after. The gate used Docker 29.10.1,
`node:24-alpine` resolved to its local image ID, and the real server and
organization runner with a scripted loopback model. The gate ran as a
non-root user and set `METRO_SANDBOX_USER` to that user's `uid:gid` so
commands could write to the runner-created default folders.

- Chat commands ran in `/workspace` as the sandbox user, with MCP offered.
  The probes could not read the sibling, another Space's folder, the
  runner's workspace or token, or the runner user's home. No canary
  content appeared and no runner environment variables were exposed
  except the in-container path `METRO_SPACE_ROOT`. Writes outside the
  mount were refused. A Space with a chosen folder was isolated too.
- A background task mounted only its assignment's folder. Docker inspect
  showed a single bind mount, all capabilities dropped and a read-only
  container root filesystem. The later runs covered default as well as
  chosen Chat folders and checked that **Use Default** returned Chat to
  its own folder, separate from the Spaces' default and chosen folders.
- Restarting without Docker withdrew Chat commands, tasks and MCP. A
  command pending at restart was refused even when approved afterward.
  The operator waiver restored commands and tasks, not MCP. The host
  sibling canary was readable in that unsandboxed control. Cleanup left
  no containers and removed the temporary state folder.
- Not tested by this gate: rootless Docker, other images, background task
  networking (covered separately by `tasks.py`), Windows or macOS. The
  lane did not drive the desktop against a real server or test the
  Windows and macOS built-in runners. This is not a publication record.

See [Real Docker gate for Chat runners](development.md#real-docker-gate-for-chat-runners).

The documentation follow-up passed 22 `metro_docs` tests and the packaging
suite (309 collected, 23 skipped). Local Markdown link and anchor checks
found no new broken links.

## Source only: Metro 0.7.5 full agent replies

- The full-replies lane's server and terminal Cargo suites passed 1,151
  tests with 0 failures and 1 ignored. Loopback model fixtures checked
  whole stored room, thread, Chat and Chat thread replies, the whole
  mirror in a parent room, and the incomplete notice on a provider
  output-limit stop. Unit tests covered whole Page answer data and
  inclusion of the last wrapped line of a terminal agent entry.
- After merge (`2345c5b`), the full `nsh test` suite with NSH 0.6.1 and
  `dev/node_modules` present passed 1,438 tests, 0 failed. It includes
  a roughly 200 KB answer with fenced code, tables and lists, the last
  line and full Copy, collapsed thinking and tools, a whole parent-room
  mirror, and a long human message that still folds.
- The bundled-docs check on this update passed all 22 `metro_docs` tests.
- The terminal follow-up passed all 9 `metro-tui` tests, formatting,
  strict Clippy, the real Linux PTY check with a scripted model, and all
  22 `metro_docs` tests. The regression test checks the last line of a
  long completed `thread` mirror and confirms that thread status entries
  and human messages still keep the display limit.
- This does not verify every provider stop-reason mapping. Read Aloud
  still stops at 4,096 characters. This is not a publication record.

## Source only: Metro 0.7.5 admin panel refresh

- Admin lane `14eb0a4`: browser test 44 passed, `admin_users` 10 passed,
  formatting and strict server Clippy clean. The lane checked 132
  captures (33 states at 1440 and 390 px in light and dark) without
  horizontal overflow. Its measured minimums were 5.45:1 for text and
  3.23:1 for non-text controls. The post-merge server library check
  reported 662 passed and 1 ignored; `admin_users` again passed all 10.
- On merged `6e3eccd`, the [admin browser test](development.md#admin-panel-browser-test)
  passed all 44 checks, 0 failed, using headless Chromium 1208 in the
  Playwright v1.58.2 Noble image with `--network none`. The test uses a
  mocked admin API and covers the theme and
  storage, section navigation, search, reset visibility, dialog focus,
  narrow layouts, reduced motion, and CSP.
- The bundled-docs suite (`cargo test --locked -p metro-server --lib
  metro_docs`) passed 22 tests after the release notes were updated.
- Not verified: Firefox, Safari, touch hardware, screen readers, or
  forced-colors rendering beyond the browser test's focus/outline check.
  This is a source verification record, not a release record.

### Sender Notices follow-up

On `6e3eccd`, ten consecutive runs of
`nsh test src/features/senderNotices/SenderNotice.test.tsx` passed all
41 tests each (410 passes, 0 failures). The earlier one-off in the full
desktop run did not recur with the unmodified test file.

In a scratch copy, the affected case passed with 0–3 additional seconds
of virtual time after re-entering the Space. With 4–6 additional seconds
it timed out waiting for `id:staged:accepted.txt`: the accepted send's
response can retire that file before the test looks for it. This
demonstrates a timing-sensitive intermediate assertion: with the extra
four seconds and only that assertion removed, the eventual cleanup and
draft-preservation checks passed. The original
full-suite summary retained only the failed case name, so it does not
establish that this was the exact assertion that failed then.

The test-only fix holds the acknowledgement until the staged-file check,
new attachment and new draft are in place. In a scratch old/new comparison
with four extra virtual seconds before the staged-file assertion, the
timed acknowledgement failed exactly that assertion and the held
acknowledgement passed with every assertion intact. As a negative
control, releasing the new gate early failed the same assertion.
`nsh check` passed, and ten full-file reruns with the fix passed all
41 tests per run (410 passes, 0 failures).

## Source only: Settings Title Case follow-up

On the 0.7.5 source after the admin merge (`8342b2b`), the TypeScript
Settings scan checked 879 labels and 18 `SettingsPageLayout` call sites.
It follows embedded components from both Settings modals and the app's
registered pages. In a temporary copy, the scan rejected sentence case
in **Conversation Summaries**, **Documents & Media**, a forwarded
button label and a helper-built picker option, but ignored an unrelated
Library heading. The production Settings navigation test renders both
embedded headings in Title Case.

`nsh check` passed with NSH 0.6.1. The full headless suite through
`METRO_NSH_WORKERS=3 python3 -B ../../packaging/nsh_ci_tests.py` passed:
1,433 tests across 105 files, with 0 failures or skips. Earlier runs
exposed stale casing assertions, which were corrected, and one Sender
Notices failure that did not recur in the focused or final full run.
The 22 `metro_docs` tests passed. Packaging: 286 passed, 23 skipped,
0 failed (41 CI-routing tests also passed on their own).

## Source only: Metro 0.7.5 release preparation

These are local source checks from 2026-12-02, not a publication record.
The admin-panel lane isn't part of this record.

### Integrated source

On `c2bad86`, the folders and Chat runner lane ran formatting, the server,
runner, runner-ext and connector test suites (1,768 passed, 3 ignored,
0 failed), and NSH 0.6.1 checks (1,432 desktop tests passed). The Settings
layout and label scan passed for 599 labels and 18 page components.

### Release candidate

- The 0.7.5 workspace and NSH manifest versions agree.
  `cargo update -w --offline` changed only the ten workspace versions
  in `Cargo.lock`; locked offline Cargo metadata and
  `python3 -B packaging/release_policy.py version` passed
  (`version=0.7.5`, `prerelease=false`).
- `cargo fmt --all -- --check`, NSH 0.6.1 `nsh check` and the Settings
  scan passed locally. The desktop CI job now runs the scan too. It
  checks the listed files and label forms, not all generated copy:
  the embedded **Conversation summaries** and **Documents & media**
  sections are examples outside the scan's file list.
- Three focused NSH files passed: browser (45), Chat runner (24), and
  Themes (10). NSH accepts only one test path per invocation; the initial
  multiple-path invocation was rejected before running any tests.
- `cargo test --locked -p metro-server --lib metro_docs` passed all 22
  tests, including selection of the newest notes and their draft label.
  Strict server Clippy first caught an unused enum variant when only
  draft notes were bundled; after the status fix,
  `cargo clippy --locked -p metro-server --all-targets -- -D warnings`
  passed, and all 22 docs tests passed again.
- `python3 -B -m unittest discover -s packaging`: 286 passed, 23 skipped,
  0 failed; `test_ci_changes.py` alone: 31 passed. The initial uncommitted
  run failed the workflow fixture (updated for the new steps) and the
  release-policy fixture (version files were ahead of `HEAD`).
- On the integrated source built before the version bump, the `folders`,
  `chat_runner`, `smoke`, `shell` and `threads` scripted-model end-to-end
  gates passed. `tasks` exceeded the fixture's 30-second default deadline;
  the same test passed with `--timeout 120` as used in CI.
- All six passed again using locally built 0.7.5 Linux server and runner
  binaries: `python3 tests/e2e/<suite>.py --timeout 60`, with
  `--timeout 120` for `tasks`. `folders` exercised two separate project
  folders and a refused overlap; `chat_runner` exercised approved shell,
  checked saves, task stops and wakes in the original Chat or thread.

### Lane scenarios and limits

- Windows environment: native-independent runner/connector tests and
  four cross-built tests under Wine passed using foreground and background
  child shells. Nobody ran native Windows `npm init -y`.
- `/clear`: five server integration tests and seven focused desktop tests
  in the clear lane passed. The busy-turn guard was tested at unit level;
  no live-turn HTTP test or native desktop clear was run in that lane.
- Settings, Files and themes: the respective lane headless suites passed.
  Files tests covered checked saves and edit preservation; the theme lane
  also captured native GTK light and dark screenshots. This doesn't verify
  the native quit prompt, title-bar close interception or theme editing in
  a web browser, on Windows or on macOS.
- Browser: the focused lane checks covered local policy and opening ten
  sites in one run. A native message-bridge gate lent a person's own tab
  in a Linux NSH 0.6.1 / WebKitGTK 2.54 container under Xvfb with the WebKit
  sandbox disabled. This wasn't on physical Linux, Windows or macOS.
- Runner folders and Chat used a real local Linux server and standalone
  runner with a scripted model. That is not a desktop-to-real-server
  Chat runner test or a test of built-in folder selection on Windows or
  macOS. The organization-runner gate was tested with feature reports;
  this record does not verify a real Docker mount for Chat.

## Source only: runner docs search (2026-12-02, local)

- Before the docs change, `everyday_questions_find_their_sections` failed:
  `runner#shell-commands` ranked fourth for “shell commands”, outside the top
  three. Moving the Windows allowlist into its own subsection restored second
  place without changing the search or the test.
- With `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0`,
  `cargo test --locked -p metro-server --lib metro_docs` passed all 22 tests.
  The full `cargo test --locked -p metro-server --lib` run had 623 passed,
  0 failed and 1 ignored benchmark.
- All nine relative links to the Shell commands and Windows environment
  headings resolved.

## Source only: Metro 0.7.4 release preparation (2026-12-01, local)

- `cargo update -w --offline` changed only the ten workspace package
  versions in `Cargo.lock`. Locked offline Cargo metadata and
  `python3 -B packaging/release_policy.py version` agreed with the desktop
  manifest on 0.7.4; the policy reported `prerelease=false`.
- `cargo fmt --check` and `nsh check` with NSH 0.6.1 passed.
- `cargo test --locked -p metro-server metro_docs` passed all 22 tests,
  including selection of the newest release notes and the bundled-doc
  exclusions.
- `python3 -B -m unittest discover -s packaging` ran 309 tests:
  **286 passed, 23 skipped, 0 failed**. The separate 31-test
  `test_ci_changes.py` run passed, including the check that CI's docs
  exclusions match the server build.

These are local checks, not a publication record.

## Source only: background tasks and agent commands (2026-12-01)

Unreleased at the time of these checks. The reviewed product cut
`a387bea` includes standalone and built-in paging, durable terminal
receipts and legacy output fairness.
The reviewed L8 tests merged in `33ec3de`. Each result below keeps its
original test and runtime scope; merging the tests doesn't turn those
checks into an integrated CI run, a release result or evidence of
a person using the native desktop UI.

- **Early broad desktop checks:** the local NSH sweep at `0a27faf`
  recorded 1,293 tests with 15 failures. The same 15 failed in a
  134-test rerun at internal revision `7439bbb`: 11 in `savedWorkspaces.test.tsx`
  and one each in `SenderNotice.test.tsx`, `Replies.test.tsx`,
  `Refs.test.tsx` and `LocalTools.test.tsx`. That comparison did not
  establish a main-branch baseline. The exact upstream baseline
  `b3fc81b` later passed all 134 tests in those five files. See the
  [PR #39 CI follow-up](#pr-39-ci-follow-up-2026-12-01).
- **L8 legacy standalone (`ca3fedc` test lane):** the builder reported
  `tests/e2e/tasks.py` passing locally with real Linux server and standalone runner binaries
  and a loopback scripted model. This covered runner OS and old-peer
  capability, approval, running count and output, member Stop and
  process-tree cleanup, exits and wakes (live delivery, quick exit and
  wake chains included), membership loss, standalone crash recovery,
  agent Stop, thread deletion, batched detach and API list cursors.
  It did not exercise negotiated standalone reporting.
- **L8 built-in runner (`ca3fedc` tests on `d82d46a`):** the builder
  reported the separate `METRO_TEST_BUILTIN_DESKTOP_BIN` gate passing with the real Linux
  launcher, a stand-in UI process, a real server and a scripted model:
  negotiated paging, reporting the task, reading output, Stop and a
  wake. This is a launcher/bridge run, not a native GUI check.
- **Early L8 web (`ca3fedc` test lane):** the builder and Sol's
  independent check each reported 12/12 in Playwright Chromium
  with the web build, real server and standalone runner. They included
  the Tasks view, Stop, Show task and the Space command control. The
  second client signed in and opened the room after the save: this
  proves a fresh read, not a live update in an already-open second
  client. Host Chromium stalled before sign-in and supplied no passing
  evidence. This is browser evidence, not native-window evidence.
- **Later L8 web (scenario introduced in `46f2875`):** the builder and Sol's
  independent review each reported 12/12 using Chromium in a Playwright
  container, including **Show task**. Sol reran with copied binaries,
  without rebuilding in the builder's target. In this check the member
  already had the room open when the owner saved
  the policy. Opening the member's **Agent commands** menu explicitly
  refreshed the mode without reloading or navigating. This verifies
  a user-triggered refresh, not passive push to an open client.
  A supplemental docs-review rerun with host Chromium had 3 passes
  and 9 failures, including DevTools timeouts during sign-in or refresh
  and one runner-fixture failure. It
  establishes neither a passing gate nor a regression; the passing
  explicit-refresh runs were in the Playwright container.
- **L8 Docker:** the builder reported the separate live
  `METRO_TEST_TASK_DOCKER_IMAGE` run passing with a pinned image and a
  private bridge HTTP fixture: the background task reached the fixture;
  foreground shell did not. The Docker gate was also independently
  verified. This is evidence for the network split, not for crash cleanup
  of a Docker task across a host reboot.
- **Command-policy tests:** `ca3fedc` adds the policy checks in
  `tests/e2e/shell.py` and wires task gates into CI. The tests cover
  dedicated Space owner changes, a member refusal, stale revision
  refusal, and leaving an existing approval pending. Adding these
  checks is not evidence of a completed CI run.

**Later L8 builder reports, each against the stated product cut:**

- **`d42a40a`**, test commit `9146358`: real standalone runner with
  68 tasks live simultaneously across two acknowledged pages, with
  output readback and Stop.
- **`138ec6a`**, test commit `50b8274`: real standalone runner with a
  committed terminal page whose ACK was dropped. After a real server
  restart, the exact page was replayed and the original receipt returned;
  the task produced one end and one wake.
- **`84bd8af`**, test commit `739eee6`: with a real Linux built-in
  launcher and a UI stand-in, the test inspected SQLite to verify that
  the server persisted the terminal receipt and confirmed the final
  tail. It also observed one wake. The test did not verify launcher
  consumption of the receipt or inject built-in ACK loss or a restart.
- **Exact product cut `3a4c60e`**, test commit `217c67a`: the normal
  legacy standalone gate verified that the Start result contained
  `ready` in its initial task-output block, without an opt-in.

**Integrated Rust (local, `a387bea`):** Started before the test-only L8
merge. The command below exited `0`: **1,297 passed, 0 failed, 1 ignored**
(local log: `/tmp/opencode/metro-074-integrated-rust.log`).

```sh
cargo test --locked -p metro-server -p metro-runner -p metro-runner-ext --no-fail-fast -- --test-threads=1
```

This covers `metro-server`, `metro-runner` and `metro-runner-ext`, not
the connector or desktop suites, native platform gates, or L8 E2E and
browser runs.

See the [PR #39 CI follow-up](#pr-39-ci-follow-up-2026-12-01) for the
later integrated CI and automated native Windows results.

**Pending:** built-in lost-ACK/restart fault injection, manual native
Linux desktop Start/Stop/wake, manual native Windows and macOS task
use, and macOS crash behavior remain unverified.

## PR #39 CI follow-up (2026-12-01)

The [initial PR run, `46643254755`](https://github.com/wnzn/metro/actions/runs/46643254755),
was not green. The desktop, Rust and packaging fixes below were first
checked locally; the subsequent GitHub Actions results are listed separately.

- **Desktop:** the initial CI job reported 14 failures across five
  files. The pinned harness locally reproduced those 14 at `f16fbb0`,
  plus one additional startup request-count failure. All 134 tests in
  the five affected files passed at exact upstream `b3fc81b`. After
  fixing how Tasks and composer probes interact with Space
  reconciliation, the builder's `99d5f89` (cherry-picked as `5d99994`)
  passed `nsh check` and the full pinned NSH 0.6.1 harness:
  **1,294 passed across 97 files, no failures or skips**.
- **Rust job:** the job reached `tests/e2e/settings.py`, where an exact
  attachment assertion rejected the newly reported `platform: null`.
  `73c8860` (builder commit `80db4ef`) updates the test to verify the
  field before check-in, after the runner reports, and on reattachment.
  The builder reproduced the original failure on fresh `f16fbb0`
  binaries and passed the patched settings test and downstream checks
  locally: device connector, intelligence, schedules, library,
  attachments, web search, Pages, agent Pages, the TUI PTY test, and
  the separately built updater fixture.
- **Packaging:** the initial workflow assertions still expected the old
  debug build without `metro-desktop`. `3c1fcca` and `e050772` update
  the expectations for one five-binary build and reject duplicate build
  commands even when prefixed by environment assignments. Local full
  packaging discovery passed **338 tests, 30 skipped, 0 failed**.
- **Containers:** the initial job's browser gate passed **12/12**,
  then the Docker network fixture failed. All three fixes were
  test-only:
  - `9eb9d3f`: preserve the rootless Docker endpoint or context in
    the fixture. It previously cleared `HOME` and lost the rootless
    `DOCKER_HOST` or context selection, so the runner's Docker preflight
    exited `2`.
  - `b9a44c0`: use shared `RUNNER_TEMP` for the workspace. The CI
    service's `PrivateTmp` hid the `/tmp` workspace from the separate
    rootless Docker daemon, so Docker exited `125` before the probe ran.
  - `6509815`: set the workspace directory to `0755` and the probe file
    to `0644` so the sandbox user can read the bind probe even under a
    restrictive umask. The private state directory stays private.

**Subsequent GitHub Actions runs:**

- [`46662162189`](https://github.com/wnzn/metro/actions/runs/46662162189)
  at `9eb9d3f`: failed in `containers`; all other jobs that ran passed.
- [`46667682652`](https://github.com/wnzn/metro/actions/runs/46667682652)
  at `b9a44c0`: all checks that ran passed, including `containers`.
- [`46671886232`](https://github.com/wnzn/metro/actions/runs/46671886232)
  at `6509815`: all checks that ran passed, including `containers`.

All three runs skipped release and publish jobs. In each run,
`package-smoke / windows-tests` passed the native Windows step that
requires one passing result for each exact built-in task test: running
under `cmd.exe` and stopping the task through its Job Object, and
reporting the Windows platform and shell. This is automated native
coverage, not a manual Windows or macOS GUI check.

## Source only: Metro docs tools for agents (2026-12-01, local)

`metro_docs_find` and `metro_docs_read`, in the source after 0.7.3, on
branch `feat/metro-help-docs` (`be0b14a`, review fixes `7569188` and
`9d9c721`, and the commit that adds the final round of fixes). Not a
release.

**Automated tool and prompt checks (scripted models only).**

- `cargo fmt --all --check` and `cargo clippy -p metro-server --all-targets
  -- -D warnings` passed.
- `cargo test -p metro-server` on the final source: **969 passed, 0 failed,
  1 ignored** (the manual grouped-history benchmark). Earlier runs had no
  failures either: `be0b14a` 958 passed, `7569188` 965 and `9d9c721` 968,
  each with the same test ignored.
  - 22 `metro_docs` unit tests cover:
    - splitting into sections: ids, heading paths, code fences and
      indented headings;
    - word forms, the fixed synonyms and whole-word phrases ("return
      online" stays as typed);
    - reading in parts, unknown ids, and release names (exactly three
      numbers, no leading zeros);
    - output that stays valid JSON in a complete `<docs-data>` envelope
      within small limits and with multibyte text;
    - activity that reports exactly what the model got under a small
      limit: the delivered count or character range.
  - Ranking checks assert a section within the top *n* results; the
    observed rank on the final source is given in brackets:
    - "delete a space": `spaces#spaces-and-members` asserted in the top 5
      (observed 4th);
    - "connect a runner to my space": `runners#5-attach-it-to-a-space`
      asserted in the top 5 (observed 1st);
    - seven more everyday questions are checked the same way.
  - The prompt tests show the one tools note and both schemas in room and
    Chat prompts, never in the locked core or Page prompts.
  - The HTTP tests show both tools offered to a personal Chat model.
  - The prompt-size guard measured Space `(4480, 4662, 10)` and Chat
    `(3264, 2333, 5)` (system characters, tool-schema characters, tools):
    386 and 786 characters more than without the tools.
- `python3 -B -m unittest discover -s packaging` on the final source: 307
  tests, **284 passed and 23 skipped**, no failures. On `7569188` and
  `9d9c721` it was 306 tests: 283 passed and 23 skipped.
  - This includes the CI change rule: Markdown directly under `docs/` runs
    the `rust` and `containers` segments, except this file and
    `development.md`.
  - A test reads `crates/server/build.rs`'s excluded list and checks that
    the rule agrees with it for every file in `docs/`.
- With a temporary `docs/released-1.md`, and later `docs/released-0.7.03.md`,
  the server build failed with the release-name message. It built again
  once the file was removed.
- End-to-end scripts against freshly built debug binaries and local model
  doubles passed on the final source: `smoke.py`, `threads.py`,
  `meta_agent.py`, `settings.py`, `device_connector.py` and
  `web_search.py`. On `be0b14a`, `shell.py`, `messaging.py`,
  `compaction.py`, `intelligence.py`, `pages.py`, `schedules.py`,
  `library.py`, `attachments.py` and `agent_pages.py` also passed.

**Not done.** No live model answered questions about Metro with these
tools, so answer quality and the advice an agent gives are unverified. The
desktop's activity labels for the tools were not checked: `nsh check` and
`nsh test` weren't available locally. The server image wasn't built with
the new `docs/` copy, and nothing ran on macOS or Windows.

## Source only: public HTTPS agent browser (2026-12-01, local)

- Targeted Metro server browser unit tests and HTTP tests exercised opt-ins,
  legacy `allow`, explicit `public_always`, rechecks at claim and result
  after switching back to Ask, and the legacy claim shapes.
- NSH typecheck and targeted browser, bridge, settings and inspector tests
  used fake page or server jobs. They cover approval once for the exact
  origin without saving, no approval for a new origin by default, public
  automatic authorization only under the new policy, unsupported and Off
  states, and reloading 50 saved sites without dropping valid entries.
- `apps/desktop/dev/screenshots/check-browser-layout.sh` ran three native
  Xvfb checks with stock NSH 0.6.1, GTK 4.18.6 and WebKitGTK 2.54.0 in
  a network-isolated Linux container. With no sites, the real WebView
  handshake passed. The fixture refused automatic private browsing and
  refused an unconfigured loopback origin. After local configuration and
  approval, it opened the loopback page, read it and clicked its button;
  the next read confirmed the click. It refused to read the value of or
  type into the fixture's marked credential field. The other two checks
  verified the hidden viewport in light and dark.

The independent gate on `f72df09` passed NSH typecheck and all 1,220
desktop tests across 93 files. Its full-app Linux GTK/WebKitGTK run used
a synthetic public-shaped hostname and a valid HTTPS certificate from
the isolated container's disposable CA. The real desktop and server
opened, read, typed and clicked on the controlled page with no saved
sites, first after exact-origin approval and then without prompting under
**Allow always**. The fixture observed the input and click; a subsequent
snapshot and console read confirmed the change. Switching back to Ask
prompted on a subsequent run, as did legacy `allow`. The fixture target
was mapped to loopback inside the container; no public internet target was
contacted.

The same gate's full server suite reported 941 passed, 1 failed and 1
ignored. The sole failure was `typical_space_and_chat_prompts_stay_small`:
the Space and Chat system prompts measured 4,120 and 2,905 characters.
The first wording-only attempt measured 4,076 and 2,900; the latter still
failed the strict `< 2,900` assertion.

With the shorter notes, the exact size test passed against a freshly built
server, with all assertions unchanged. The Space tuple (system characters,
tool-schema characters, tools) was `(4076, 3876, 8)` and Chat was
`(2895, 1547, 3)`. The `--lib prompt` filter passed 13 tests, `--lib
browser` passed 17, and the browser and web-search integration suites
passed 2 and 21, respectively. No failures or ignored tests in those runs.

The final source-only gate at `2343174` reran the full server suite:
**942 passed, 0 failed, 1 ignored** (the manual grouped-history benchmark).
The prompt-size guard passed in the full suite and in isolation. Matching
desktop and launcher Git trees carried forward the NSH typecheck, **1,220
desktop tests** across 93 files and all three Linux GTK/WebKitGTK native
fixture checks. The full-app controlled HTTPS run used the earlier
`f72df09` server; it was not repeated at `2343174`. No physical Linux
session, macOS or Windows was tested for this change.

The 0.7.3 browser review follow-up passed 19 Rust browser-filtered tests,
2 browser HTTP tests and 21 web-search HTTP tests. The isolated prompt
guard passed with Space `(4076, 3876, 8)` and Chat `(2888, 1547, 3)`.
`cargo fmt --all --check` and server Clippy with warnings denied passed.
NSH typecheck and the full desktop suite passed: 1,221 tests across 93
files, with no failures.
Three Linux GTK/WebKitGTK fixture checks passed again, including refusal
to click or type into the marked credential field.

For the local 0.7.3 preparation, `cargo metadata --offline --locked
--no-deps --format-version 1` reported all ten workspace crates at 0.7.3.
The lockfile comparison found only those ten version changes.
`python3 -I packaging/release_policy.py version` reported `version=0.7.3`
and `prerelease=false`. One policy test failed before the bump was
committed: its no-bump case compared the new working-tree version with
the old `HEAD`. After the bump was committed,
`python3 -B -m unittest discover -s packaging -p 'test_release_*.py'`
passed all 81 tests (assets, policy and workflows). These are local
checks, not a publication record.

### Source only: Google in the native Web tab (local)

Reused the real Linux GTK/WebKitGTK app harness under Xvfb (NSH 0.6.1,
GTK 4.18.6, WebKitGTK 2.54.0) with a fresh server and desktop profile,
no saved sites and no `METRO_BROWSER_DEV_ORIGINS`. The container had
outbound HTTPS for this check. A local scripted agent received
`can you open google.com on the browser` via the normal Space-room
message route. Its only calls were `browser_open("https://www.google.com")`
and `browser_snapshot`; there was no typing, click or form submission on
Google.

- **Ask every time** (default): the inspector's Web tab asked for
  `https://www.google.com`. The operator clicked **Allow for this run**.
  The Web tab showed Google and both tools returned the Google page.
- **Allow always**: after changing the default in Settings, still with zero
  saved sites, the operator minimized the inspector before sending the
  same message. The agent's first page opened the Web tab and showed
  Google. Both tools succeeded; the run asked for no approval.

Both snapshots returned `Page: Google — https://www.google.com/` and
page text including `Sign in` and `Philippines`. The event log shows one
approval and one approval resolution (both for Ask), four successful
tool results and no errors. Earlier Ask attempts showed Google and returned
its snapshot, but `browser_open` reported `no_page`, even after waiting
past an initial blank page. The final fix also confirms an already
loaded page again if a trailing navigation notice interrupts the read.
It does not navigate twice. The final screenshots and sanitized tool
results are under `~/.cache/metro-071/scratch/google-live-073.psXXXD/`:
`default-zero-sites.png`, `ask-approval.png`, `ask-google.png`,
`always-zero-sites.png`, `always-before.png`, `always-google.png`,
`tool-results.jsonl` and `events.json`. This was a source build under
Xvfb with a scripted model, not a release or physical desktop check.
NSH typecheck, 31 browser tests, 24 bridge tests, 3 browser-settings
tests, 5 inspector layout tests and all 3 native GTK fixture checks
passed after the fix.

The settings-link and bare-host follow-up passed NSH typecheck, 32
desktop browser tests, 5 inspector layout tests, 21 Rust browser-filtered
tests and 2 browser HTTP tests. The prompt guard passed at
`(4095, 3876, 8)` for Space and `(2893, 1547, 3)` for Chat. Shared address
vectors exercise both the address field and `browser_open`.

### Source only: Google with fresh browser defaults (local)

With a fresh SQLite database and desktop profile in the same outbound
Linux GTK/WebKitGTK harness, the normal create-Space route produced a
built-in agent with **Browse in Web** already enabled. The new account
reported the personal Chat browser switch on and **Ask every time**.
There were no saved sites, agent tool edits or preference writes.

The scripted model received `can you open google.com on the browser`
once in the Space and once in personal Chat. In both runs it sent
`browser_open("www.google.com")` and `browser_snapshot`. Each run showed
one approval card for `https://www.google.com`. After **Allow for this
run**, the Web tab showed Google; both tools succeeded and the snapshot
returned Google's page text. Neither run clicked or typed on Google
or submitted a form. In the Space run, **Browser settings…** first took
the operator to the Agent browser section, and returning to Web left the
same approval pending.

Screenshots (`space-approval.png`, `approval-settings-destination.png`,
`space-google.png`, `chat-approval.png`, `chat-google.png`), the initial
settings and catalogue, and sanitized tool and event results are under
`~/.cache/metro-071/scratch/google-default-073.EdxzjD/`. This is local
Xvfb evidence with a scripted model, not a release check.

The full Rust server suite passed **947 tests, 0 failures, 1 ignored**.
It covered the 0.7.2-shaped database upgrade and confirmed that later
owner and Chat opt-outs survive restart. The isolated prompt guard
passed at `(4065, 3876, 8)` for Space and `(2897, 1547, 3)` for Chat.
Server Clippy with warnings denied, Cargo formatting, and NSH typecheck
passed. Affected desktop suites passed: browser (32), inspector layout
(5), inspector (40), browser settings (4), and web search settings (18).

The final source cleanup restored the 0.7.2 Room identity verbatim. The
unchanged prompt guard passed at `(4094, 3876, 8)` for Space and
`(2878, 1547, 3)` for Chat. The Rust prompt and browser tests, server
Clippy, formatting, NSH typecheck, browser settings and inspector layout
tests passed. A native GTK/WebKitGTK check with outbound networking
disabled confirmed that **Browser settings…** shows the Agent browser
heading, Status and policy controls without answering the pending
approval. Screenshot: `~/.cache/metro-071/scratch/browser-settings-heading.3TqVmD/heading-visible.png`.

## Published: Metro 0.7.6 (2026-12-07, GitHub release v0.7.6)

The stable [Metro 0.7.6 release](https://github.com/wnzn/metro/releases/tag/v0.7.6)
was published at `2026-12-07T14:10:08Z` (marked Latest, neither draft nor
prerelease). The remote tag points to `d2742d8de412bf19bcb1f0d0082ee429d66cb6d6`,
the merge of [PR #43](https://github.com/wnzn/metro/pull/43) at `13:34:41Z`
(PR head `a963e6586224a492641a474cc40fabb27e64ac3b`). The `ci.yml` push
to `main`, [run 47832086402](https://github.com/wnzn/metro/actions/runs/47832086402),
passed on attempt 1 (`13:34:44Z` to `14:10:13Z`). See the
[0.7.6 guide](released-0.7.6.md) for shipped changes.

**Release CI.** 29 jobs passed, five were skipped, none failed.
`metro-ci-linux-docker-services-2` ran `rust`, `containers`,
`release / runner-linux` and `release / desktop-linux`.
`metro-ci-macos-arm64` ran `release / desktop-macos`; the other jobs
that ran used GitHub-hosted runners.

- Workflows, release policy, packaging, desktop, Rust and both container
  jobs passed. The desktop job checked app-wide Title Case labels,
  `nsh check` and the isolated NSH headless test suite. The Rust and
  container jobs passed the workspace tests, e2e suites, headless Chrome
  web app tests and media preprocessing tests without model weights.
- Release metadata, UI, three desktop packages, the Linux runner package,
  unattended native Windows tests and the unsigned Windows MSI preview
  passed. The ad hoc signed macOS app passed its headless installed-app
  check on `metro-ci-macos-arm64`.
- Publishing authorized and tagged the exact commit, assembled assets,
  built amd64 and arm64 server and runner images, checked the weight-free
  amd64 media image and offline reference worker, signed the images and
  assets, and checked uploaded digests before publication.
- `package-smoke`, `release / windows-update-builds`,
  `release / windows-distribution / updates`, `release / assets` and
  `publish / windows-sign` were skipped.

**PR CI.** [Run 47827894998](https://github.com/wnzn/metro/actions/runs/47827894998)
at PR head `a963e65` passed on attempt 1: 18 passed, none failed, three
skipped (`release-policy`, `release`, `publish`). It passed workflows,
packaging, desktop, Rust, both container jobs and all package smoke jobs,
including the three desktop packages, the Linux runner, native Windows
debug tests, the unsigned MSI preview and native Windows script and MSI
update tests.

**Assets (22).**

| File | Verification |
| --- | --- |
| `Metro-0.7.6-linux-x64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle |
| `Metro-0.7.6-macos-arm64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle; CI ad hoc signed the app, no notarization step |
| `Metro-0.7.6-windows-x64.zip` + `.sha256` | Signed manifest; no Authenticode signing job ran |
| `Metro-0.7.6-windows-x64.unsigned-preview.msi` + `.sha256` | Signed manifest; unsigned preview |
| `Metro-runner-0.7.6-linux-x64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle |
| `install-metro-linux.sh`, `install-metro-macos.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Signed manifest; the PowerShell scripts have no signature blocks |
| `IMAGES.txt` | Signed manifest |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest using
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.7.6/IMAGES.txt)
from the signed manifest:

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.7.6` | `sha256:770a47aa06d43ba2359ce597ea53bf0d96958efd543f1c7335a1b4192d9adeb3` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:faf1ee4a4074f13bb644931fe26d1fa173a651e2fca54d9ed5f67e1a5bb0360b` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:29110a41a89baadc1605e8b0d05a3eeda4ff6c0d8039e0ef00d9611772e9491d` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.7.6` | `sha256:b3ef0a65d16827f4dbb8bcdd6d91924e17ea1b2313d84a81e0aa958dcb6b4d16` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:fe55754dcef08f1c1b275804ddcec85826693d63513119ed23702f71945f1402` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:8e653767864bf26474cd0f76e8c25b436235217203b6ee602702c3d075015892` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.6` | `sha256:c389787d2ff60c9667b400137375f77991a43a1c31ef33d3a0d2700bb63e56da` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:8757fff2950e3b9f4625a1f4d445b205de1140dc420505a470a91eb4f2f44c8f` | `linux/amd64` |

**Independent publication checks (read-only).**

1. `gh api` checked `/releases/latest`, PR #43, and the Actions run and
   job metadata. `git ls-remote origin 'refs/tags/v0.7.6*'` agreed with
   the fetched tag, PR merge commit and release run SHA
   (`d2742d8de412bf19bcb1f0d0082ee429d66cb6d6`).
2. `gh release download v0.7.6 -R wnzn/metro -p '*'` fetched all 22
   assets into a fresh directory. Strict `sha256sum --strict --check`
   passed all 17 `SHA256SUMS` entries and all five `.sha256` sidecars.
3. Installed checksum-pinned Cosign **v3.1.4** with
   `sh packaging/release-signatures/install_cosign.sh <cosign>` and ran:

   ```sh
   python3 -I packaging/release-signatures/release_signatures.py verify \
     --version 0.7.6 --revision d2742d8de412bf19bcb1f0d0082ee429d66cb6d6 \
     --cosign <cosign> --directory <downloads>
   ```

   The gate verified `SHA256SUMS` and all three signed tarball bundles
   (`Release signature gate: verify OK`).
4. `docker buildx imagetools inspect --raw` (Buildx v0.39.1) returned
   identical bytes by version tag and digest for all three indexes.
   Independent SHA-256 checks matched all three indexes and five platform
   manifests, and each index mapped its platforms to the digests in
   `IMAGES.txt`. Cosign verified one signature for each of the eight
   digests against `release-images.yml@refs/heads/main`, the GitHub
   Actions OIDC issuer, `wnzn/metro`, `refs/heads/main`, `push`, exact
   commit `d2742d8de412bf19bcb1f0d0082ee429d66cb6d6`, and the four signed
   annotations (`org.opencontainers.image.revision`,
   `org.opencontainers.image.version=v0.7.6`,
   `org.opencontainers.image.source`, `dev.metro.source-ref`).

**Limits.** The independent checks did not run the downloads or containers,
pull image layers, or independently assess native code signing. The
native Windows checks were unattended, and the macOS install check did
not launch a GUI. Real vendor accounts and sign-ins, production auth,
pretrained media ranking quality, native WebView download staging,
physical microphone capture and voice playback remain unverified. See
the [full unverified list](../AGENTS.md#docs-and-releases).

## Published: Metro 0.7.5 (2026-12-02, GitHub release v0.7.5)

The stable [Metro 0.7.5 release](https://github.com/wnzn/metro/releases/tag/v0.7.5)
was published at `2026-12-02T13:51:08Z` (marked Latest, neither draft nor
prerelease). The remote tag points to `1c5e82f0346e0538ac09276aa7603e2c5877ccec`,
the merge of [PR #41](https://github.com/wnzn/metro/pull/41) at `13:12:47Z`
(PR head `2a2e5d673dec0d669eb20b7a33ac82f01ba9b8c3`). The `ci.yml` push
to `main`, [run 46889099042](https://github.com/wnzn/metro/actions/runs/46889099042),
passed on attempt 1 (`13:12:55Z` to `13:51:15Z`). See the
[0.7.5 guide](released-0.7.5.md) for shipped changes.

**Release CI.** 29 jobs passed, five were skipped, none failed.
`metro-ci-linux-docker-services-2` ran `rust`, `containers`,
`release / runner-linux` and `release / desktop-linux`.
`metro-ci-macos-arm64` ran `release / desktop-macos`; the other jobs
that ran used GitHub-hosted runners.

- Workflows, release policy, packaging, desktop, Rust and both container
  jobs passed. The amd64 container job reported Landlock ABI 8, passed
  all 12 headless Chrome web app tests and all 83 media protocol and
  preprocessing tests with a test encoder and no model weights.
  A Docker background task reached a private HTTP fixture; foreground
  shell could not.
- Release metadata, UI, three desktop packages and the Linux runner
  package passed. Unattended native Windows tests passed the launcher,
  update and rename fixtures, scripted sign-in and credential storage,
  built-in task Job Objects and platform reports, and all 24 tests in
  `desktop_local_runner`, `desktop_tools` and `desktop_runner`. The
  unsigned MSI preview passed install into a chosen folder, payload and
  server checks, uninstall, and the native upgrade, repair and downgrade
  fixtures. The ad hoc signed macOS app passed its installed-app check
  in a path with spaces. There was no Aqua session (`launchctl
  managername: System`), so that check was headless.
- Publishing authorized and tagged the exact commit, assembled assets,
  built amd64 and arm64 server and runner images, checked the
  weight-free amd64 media image and offline reference worker, signed the
  images and assets, and checked uploaded digests before publication.
- `package-smoke`, `release / windows-update-builds`,
  `release / windows-distribution / updates`, `release / assets` and
  `publish / windows-sign` were skipped.

**PR CI.** These were three separate runs, each on its first Actions
attempt, not retries of the release run.

1. [Run 46876250334](https://github.com/wnzn/metro/actions/runs/46876250334)
   at `4e775b9` (`11:57:07Z`–`12:15:00Z`): eight passed, six failed, five
   skipped. Both container builds and all three desktop packages
   rejected three unattributed file glyphs. `windows-tests` also failed
   to compile a Windows junction test whose `chosen::Limits` fixture
   lacked `protected` and `roots`. Fix `c1ba16d` replaced the glyphs
   with verified pinned upstream icons, recorded the attributions,
   added notice coverage to ordinary packaging tests, and corrected
   the Windows fixture and two Unix-only runner-ext test paths.
2. [Run 46881059395](https://github.com/wnzn/metro/actions/runs/46881059395)
   at `51ebefc` (`12:26:10Z`–`12:47:11Z`): 16 passed, one failed, four
   skipped. The native task test expected exit 3 but received 0: the
   test used the deliberately allowed `USERNAME` as a scrubbing probe
   and didn't group its conditional. Fix `0b662bc` made the foreground
   and background tests assert that the parent has `CARGO_MANIFEST_DIR`
   and verify that the child doesn't inherit it. The task conditional
   was grouped; the allowlist did not change.
3. [Run 46885362680](https://github.com/wnzn/metro/actions/runs/46885362680)
   at final head `2a2e5d6` (`12:51:38Z`–`13:11:52Z`): 18 passed, none
   failed, three skipped. It passed workflows, packaging, desktop, Rust,
   both container jobs and all package smoke jobs, including the three
   desktop packages, the Linux runner, native Windows debug tests, the
   unsigned MSI preview and native Windows script and MSI update tests.
   `release-policy`, `release` and `publish` were skipped.

**Assets (22).**

| File | Verification |
| --- | --- |
| `Metro-0.7.5-linux-x64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle |
| `Metro-0.7.5-macos-arm64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle; CI ad hoc signed the app, no notarization step |
| `Metro-0.7.5-windows-x64.zip` + `.sha256` | Signed manifest; no Authenticode signing job ran |
| `Metro-0.7.5-windows-x64.unsigned-preview.msi` + `.sha256` | Signed manifest; unsigned preview |
| `Metro-runner-0.7.5-linux-x64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle |
| `install-metro-linux.sh`, `install-metro-macos.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Signed manifest; the PowerShell scripts have no signature blocks |
| `IMAGES.txt` | Signed manifest |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest using
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.7.5/IMAGES.txt)
from the signed manifest:

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.7.5` | `sha256:9abe1ed0015f69e7ff9e8a241f00d5d393149b1302a45e1a98a043f7a29316e3` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:1f43011d6d2b34a4fc3320becc8089fa822b9c495593e26af8fd9add8c8752ff` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:7fd6ae46efd0bf6b7eed43721a7f2f038d8568a20a64d558700b87c30cb12281` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.7.5` | `sha256:aa1ab2a5efc4f06e9a1db2d7dd4d96f8036418c685d2620b65a994354ee1ca70` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:6160596cdc35949ba4f8a44a5cb6b875266db3664a4fb567317ce663f9775bfe` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:35a08be0894a69b01abaaf3538b2205049f9b93ccaa376f9fc5aa5b67d814676` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.5` | `sha256:86aa56f50acb1d364ede227e436b7bc8ad59c7c680dfee4ff19ea2886fe94a1c` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:bdee1c2540960a30624a53ef3857925235b8edd5ab91fead0441bbd9a2f69e12` | `linux/amd64` |

**Independent publication checks (read-only).**

1. `gh api` checked `/releases/latest`, `/releases/tags/v0.7.5`, PR #41,
   and the Actions run, job and relevant step logs.
   `git ls-remote origin 'refs/tags/v0.7.5*'` agreed with the fetched tag,
   PR merge commit and release run SHA.
2. `gh release download v0.7.5 -R wnzn/metro -p '*'` fetched all 22
   assets into a fresh directory. Python `hashlib.file_digest` matched
   every filename, size and SHA-256 to GitHub's asset metadata. Strict
   `sha256sum` checks passed all 17 manifest entries and all five
   archive/MSI sidecars. The shell scripts matched the tagged copies.
   The Mac archive had `notify.wav` in both resource paths, and the
   package manifests declared Mac `adhoc` and Windows `unsigned-preview`.
3. Installed checksum-pinned Cosign **v3.1.4** with
   `sh packaging/release-signatures/install_cosign.sh <cosign>` and ran:

   ```sh
   python3 -I packaging/release-signatures/release_signatures.py verify \
     --version 0.7.5 --revision 1c5e82f0346e0538ac09276aa7603e2c5877ccec \
     --cosign <cosign> --directory <downloads>
   ```

   The gate verified `SHA256SUMS` and all three signed tarball bundles
   against the GitHub Actions OIDC issuer, `sign-release-assets.yml`
   on `refs/heads/main`, the source repository and ref, top-level
   `ci.yml`, push trigger, exact commit and version.
4. `docker buildx imagetools inspect --raw` (Buildx v0.39.1) returned
   identical bytes by version tag and digest for all three indexes.
   Independent SHA-256 checks matched all three indexes and five
   platform manifests, and each index mapped its platforms to the
   digests in `IMAGES.txt`. Cosign and
   `packaging/image_release.py check-signatures` verified one signature
   for each of the eight digests. Cosign required the
   `release-images.yml@refs/heads/main` identity, the GitHub Actions
   OIDC issuer, `wnzn/metro`, `refs/heads/main`, the exact commit and
   `push`. Signed annotations bound the revision, `v0.7.5`, source
   URL and ref to each digest.

**Limits.** The independent checks did not run the downloads or containers,
pull image layers, or independently assess native code signing. The
native Windows checks were unattended, and the macOS install check did
not launch a GUI. Real vendor accounts and sign-ins, production auth,
pretrained media ranking quality, native WebView download staging,
physical microphone capture and voice playback remain unverified. See
the [full unverified list](../AGENTS.md#docs-and-releases).

**Release record checks.** All 22 `metro_docs` tests and all 31
`test_ci_changes` tests passed. The packaging suite ran 310 tests
(287 passed, 23 skipped). All 18 release-signature tests passed with
`METRO_TEST_COSIGN` set to the pinned binary. `git diff --check` passed
and local Markdown link and anchor checks found no new broken links.
The server's generated docs list includes 0.7.5 as its only published
release notes, lists `next-source.md` separately and excludes this record.

## Published: Metro 0.7.4 (2026-12-01, GitHub release v0.7.4)

The stable [Metro 0.7.4 release](https://github.com/wnzn/metro/releases/tag/v0.7.4)
was published at `2026-12-01T16:58:51Z` (marked Latest, neither draft nor
prerelease). The remote tag points to `6483974615c0749b90a490466ae2bdd3a519f4da`,
the merge of [PR #39](https://github.com/wnzn/metro/pull/39) at
`16:25:19Z` (PR head `4ffe5788dcc4caa3a0f9c93860e5f119aa0ea864`).
The `ci.yml` push to `main`, [run 46690989638](https://github.com/wnzn/metro/actions/runs/46690989638),
passed on attempt 1 (`16:25:30Z` to `16:58:56Z`).
See the [0.7.4 guide](released-0.7.4.md) for shipped changes.

**Release CI.** 29 jobs passed, five were skipped, none failed.
`metro-ci-linux-docker-services-2` ran `rust`, `containers`,
`release / runner-linux` and `release / desktop-linux`.
`metro-ci-macos-arm64` ran `release / desktop-macos`; all other jobs
that ran used GitHub-hosted runners.

- Workflows, release policy, packaging, desktop, Rust and both container
  jobs passed. The amd64 container job reported Landlock ABI 8, passed
  all 12 headless Chrome web app tests and all 83 media protocol and
  preprocessing tests with a test encoder and no model weights.
  A Docker background task reached a private HTTP fixture; foreground
  shell could not.
- Release metadata, UI, all three desktop packages and the Linux runner
  package passed. Unattended native Windows tests included built-in task
  Job Objects and platform reports. The unsigned MSI preview job installed
  to a chosen folder, checked the payload, ran the server and uninstalled;
  it also passed upgrade, repair, downgrade-refusal and standard-user
  fixtures. The macOS job packaged the ad hoc signed app and passed its
  headless installed-app check in a path with spaces (`launchctl
  managername: System`); no window launched.
- Publishing authorized and tagged the exact commit, assembled assets,
  built the amd64 and arm64 server and runner images, checked the
  weight-free amd64 media image and offline reference worker, signed
  the images and assets, and checked uploaded digests before publication.
- `package-smoke`, `release / windows-update-builds`,
  `release / windows-distribution / updates`, `release / assets` and
  `publish / windows-sign` were skipped.

**Final PR CI.** [Run 46684016009](https://github.com/wnzn/metro/actions/runs/46684016009)
passed at the PR head on attempt 2 (`16:13:05Z` to `16:24:34Z`).
18 jobs passed, including workflows, packaging, desktop, Rust, both
container jobs and package smoke for Linux, Windows and macOS. Package
smoke included the Linux runner package, the Windows debug tests,
unsigned MSI preview and native Windows script and MSI update checks.
`release-policy`, `release` and `publish` were skipped. Attempt 1 of
this run failed the desktop NSH suite and the TUI PTY step in `rust`
(`15:50:53Z` to `16:12:42Z`). The earlier
[PR CI follow-up](#pr-39-ci-follow-up-2026-12-01) records initial failures
and fixes; those runs are not release CI.

**Assets (22).**

| File | Verification |
| --- | --- |
| `Metro-0.7.4-linux-x64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle |
| `Metro-0.7.4-macos-arm64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle; CI ad hoc signed the app, no notarization step |
| `Metro-0.7.4-windows-x64.zip` + `.sha256` | Signed manifest; no Authenticode signing job ran |
| `Metro-0.7.4-windows-x64.unsigned-preview.msi` + `.sha256` | Signed manifest; unsigned preview |
| `Metro-runner-0.7.4-linux-x64.tar.gz` + `.sha256` | Signed manifest and archive `.sigstore.json` bundle |
| `install-metro-linux.sh`, `install-metro-macos.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Signed manifest; the PowerShell scripts have no signature blocks |
| `IMAGES.txt` | Signed manifest |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest using
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.7.4/IMAGES.txt)
from the signed manifest:

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.7.4` | `sha256:4391cea61f91219d0e1e68324fc17b2a2cc81192250c05aea294c7001cbc3d2f` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:35b090557a76df6052c0d55d438626453d4e02ca539ede848b7343ac0c421ed6` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:7e507f8184e9644890cccc5a8294ea593da59e2d54927934f71222c74d5ef6a3` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.7.4` | `sha256:098b403c6fb3ee361d701e8686a68148c99fa5efa16f3b0159a4a7d628ed6138` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:e2f2d6544bff48cbe6f7942287e51075874386f5bdcb562a895e84550fc58b09` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:6367da96afcf55f5d20cdceb91349ff36aa0f7baf1776db99ebc9f231840d48e` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.4` | `sha256:beea353d482db8f2a18042f7226684f58286fe84a9173e3b12a35c76e0f955ae` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:7e097b77c0ec192749b70c53bf2c056d897226a76ea48d013ab59bb5048ce544` | `linux/amd64` |

**Independent publication checks (read-only).**

1. `gh api` checked `/releases/latest`, `/releases/tags/v0.7.4`, the
   tag commit's associated PR, and both Actions run and job records.
   `git ls-remote origin 'refs/tags/v0.7.4*'` agreed with the tag commit.
2. `gh release download v0.7.4 -R wnzn/metro -p '*'` downloaded all
   22 assets. Python `hashlib.file_digest` matched every filename and
   SHA-256 to GitHub's `.assets[].digest`. Strict `sha256sum` checks
   passed all 17 manifest entries and all five archive/MSI sidecars.
   The downloaded Linux installer matched the tagged file byte for
   byte; the Mac archive contained `notify.wav` in both resource paths.
   The Mac and Windows ZIP package manifests declared `adhoc` and
   `unsigned-preview`, respectively.
3. Installed checksum-pinned Cosign **v3.1.4** with
   `sh packaging/release-signatures/install_cosign.sh <cosign>` and ran:

   ```sh
   python3 -I packaging/release-signatures/release_signatures.py verify \
     --version 0.7.4 --revision 6483974615c0749b90a490466ae2bdd3a519f4da \
     --cosign <cosign> --directory <downloads>
   ```

   The gate passed for `SHA256SUMS` and all three signed tarball bundles.
   It checked the GitHub Actions OIDC issuer, the
   `sign-release-assets.yml@refs/heads/main` identity, source repository
   and ref, top-level `ci.yml`, push trigger, exact commit and version.
4. `docker buildx imagetools inspect --raw` (Buildx v0.39.1) returned
   identical bytes by version tag and digest for all three indexes.
   Independent SHA-256 checks matched all three indexes and five
   platform manifests, and each index mapped its platforms to the
   digests in `IMAGES.txt`. `cosign verify` and
   `packaging/image_release.py check-signatures` passed one signature
   per digest, eight total. Cosign required signer
   `https://github.com/wnzn/metro/.github/workflows/release-images.yml@refs/heads/main`,
   issuer `https://token.actions.githubusercontent.com`, repository
   `wnzn/metro`, `refs/heads/main`, the exact release commit, and `push`.
   Signed annotations bound the revision, version `v0.7.4`, source URL
   and ref to each digest.

**Limits.** The independent checks did not run downloaded installers,
binaries or containers, download image layers, or independently assess
native code signing. No claim is made about a native Windows session
with a person, a Mac GUI launch, native WebView download staging,
physical microphone capture or voice playback, production auth, real
vendor accounts, or pretrained media ranking quality. See the
[task checks](#source-only-background-tasks-and-agent-commands-2026-12-01)
for limits of the local task evidence.

**Release record checks.** `python3 -B -m unittest discover -s packaging`
ran 309 tests (286 passed, 23 skipped). The separate
`python3 -B -m unittest discover -s packaging/release-signatures` run
with `METRO_TEST_COSIGN` set to the pinned Cosign passed all 18 tests.
`git diff --check` and checks of the added relative Markdown links and
heading anchors also passed. Running `crates/server/build.rs` confirmed
that the server bundles 0.7.4 as its only release notes, labels
`next-source.md` separately, and excludes this verification record.

## Published: Metro 0.7.3 (2026-11-30, GitHub release v0.7.3)

The stable [Metro 0.7.3 release](https://github.com/wnzn/metro/releases/tag/v0.7.3)
was published at `2026-11-30T22:29:14Z` (marked latest, neither draft nor
prerelease). The remote tag points to `8b2ce308f0375733df072bf7f6a81f10249cc901`,
the merge of [PR #37](https://github.com/wnzn/metro/pull/37) at
`21:56:06Z` (PR head `ebac0195aacfc5392be84b90767e886df5cf5b20`).
The `ci.yml` push to `main`, [run 46521888001](https://github.com/wnzn/metro/actions/runs/46521888001),
passed on attempt 1 (`21:56:09Z` to `22:29:17Z`). See the
[0.7.3 guide](released-0.7.3.md) for shipped changes.

**Release CI.** `metro-ci-linux-docker-services-2` ran `rust`,
`containers`, `release / runner-linux` and `release / desktop-linux`.
`metro-ci-macos-arm64` ran `release / desktop-macos`; all other running
jobs used GitHub-hosted runners.

- Workflows, release policy, packaging, desktop, Rust and both container
  jobs passed. The amd64 container job reported Landlock ABI 8.
  Its headless Chrome web app check reported 10 passed and 0 failed;
  the media protocol and preprocessing suite passed 83 with a test
  encoder and no model weights.
- Release metadata, UI, all three desktop packages and the Linux runner
  package passed, as did the unattended Windows tests and unsigned MSI
  preview. The MSI installed into a chosen folder, matched the payload,
  ran its server and uninstalled. The lane also covered upgrade, repair,
  refused downgrade and standard-user fixtures. The macOS installed-app
  check ran headless (`launchctl managername: System`), with no window.
- Publishing authorized and tagged the exact commit, assembled assets,
  built the amd64 and arm64 server and runner images, checked the
  weight-free amd64 media image and offline reference worker, signed the
  images and assets, and checked the uploaded digests before publication.
- `package-smoke`, `release / windows-update-builds`,
  `release / windows-distribution / updates`, `release / assets` and
  `publish / windows-sign` were skipped on the release push.

**Final PR CI.** [Run 46518924168](https://github.com/wnzn/metro/actions/runs/46518924168)
passed on attempt 1 at the PR head (`21:38:51Z` to `21:55:10Z`). Workflows,
packaging, desktop, Rust and both container jobs passed. Package smoke
passed on Linux, Windows and macOS, including the Linux runner package,
Windows debug tests, unsigned MSI preview, and native Windows script and
MSI update jobs. `release-policy`, `release` and `publish` were skipped.

**Live Google evidence (local source builds only).** In the
[Linux GTK/WebKitGTK run](#source-only-google-in-the-native-web-tab-local),
a scripted Space agent opened and read `https://www.google.com/` with
no saved sites: Ask showed one approval and waited; Allow always showed
none and opened the minimized inspector's Web tab. The
[fresh-defaults run](#source-only-google-with-fresh-browser-defaults-local)
confirmed Browse in Web and the Personal Chat switch were on without
configuration, with Ask as the policy. A bare `www.google.com` opened
and returned Google's text after one approval in each of Space and
Personal Chat. The Space approval's **Browser settings…** link left it
pending. Both runs used stock NSH 0.6.1, GTK 4.18.6 and WebKitGTK 2.54.0
under Linux Xvfb with outbound HTTPS and a scripted model. Neither typed,
clicked or submitted a form on Google. Interaction was exercised
separately on a [controlled HTTPS fixture](#source-only-public-https-agent-browser-2026-12-01-local).
None of those tests used a published binary or physical desktop.
Agent browsing on macOS and Windows was not tested.

**Assets (22).**

| File | Verification |
| --- | --- |
| `Metro-0.7.3-linux-x64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle |
| `Metro-0.7.3-macos-arm64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle; app ad hoc signed, not notarized |
| `Metro-0.7.3-windows-x64.zip` + `.sha256` | Signed manifest; no Authenticode |
| `Metro-0.7.3-windows-x64.unsigned-preview.msi` + `.sha256` | Signed manifest; no Authenticode |
| `Metro-runner-0.7.3-linux-x64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle |
| `install-metro-linux.sh`, `install-metro-macos.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Signed manifest; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Signed manifest |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest using
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.7.3/IMAGES.txt)
from the signed manifest:

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.7.3` | `sha256:178428546b0ecfd607ed606c13f3a9d530e550b553ab6c40a9844a8f47312afc` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:c0a1dce05b0df17773a3a30c2474984625c17f7dfecc446991050f54af10fe2e` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:96e1de9e6ae8ba11ca9e94f68b459939ba130d229fe7e4ef564e1e78337d3cee` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.7.3` | `sha256:47b3f03475f0221055dc63f69c889be5b538becd64aa52947b65aea60aa586f3` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:e2ebd5b569991077346fcf22d537e2a64c4986300301fc66b9c5992b4346e8c9` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:389aa8d02f843deef54101b869ece6f88dcb590b82325fd87a5fee10153a7384` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.3` | `sha256:90e8223b461d743950eeee95ae0aaea7bbe53390bfa5df3f8fe9c1b2255ece9a` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:9f52574c91693756947c31264089bdd164d4f0eef6e6a2a8ab0b932c6e4fb413` | `linux/amd64` |

**Independent publication checks (read-only).** Downloads, tools and logs
were kept separately in `~/.cache/metro-071/scratch/record-073/check.ge6AJx`.

1. GitHub's `/releases/latest`, `/releases/tags/v0.7.3`,
   `git ls-remote origin 'refs/tags/v0.7.3*'`, PR #37 and both Actions
   runs and job records agreed with the publication record above.
2. `gh release download v0.7.3 -R wnzn/metro -p '*'` downloaded all
   22 assets. Python `hashlib.file_digest` matched every filename and
   SHA-256 to the tag endpoint's `.assets[].digest`. Strict `sha256sum`
   checks passed all 17 manifest entries and all five archive/MSI
   sidecars. The downloaded Linux installer matched the tagged file
   byte for byte, and the Mac archive contained `notify.wav` in both
   the native and NSH resource locations.
3. Installed checksum-pinned Cosign **v3.1.4** via
   `sh packaging/release-signatures/install_cosign.sh <cosign>` and ran:

   ```sh
   python3 -I packaging/release-signatures/release_signatures.py verify \
     --version 0.7.3 --revision 8b2ce308f0375733df072bf7f6a81f10249cc901 \
     --cosign <cosign> --directory <downloads>
   ```

   The gate passed for `SHA256SUMS` and the Linux desktop, Mac desktop
   and Linux runner tarball bundles. It checked the GitHub Actions OIDC
   issuer, `sign-release-assets.yml@refs/heads/main` identity, source
   repository and ref, top-level `ci.yml`, push trigger, exact commit
   and archive version.
4. `docker buildx imagetools inspect --raw` (Buildx v0.38.0) returned
   identical bytes by version tag and digest for all three indexes.
   Independent SHA-256 hashes matched all three indexes and five platform
   manifests, and each index mapped platforms to the exact digests in
   `IMAGES.txt`. `cosign verify` and `packaging/image_release.py
   check-signatures` passed one signature per digest, eight total.
   Cosign required signer
   `https://github.com/wnzn/metro/.github/workflows/release-images.yml@refs/heads/main`,
   issuer `https://token.actions.githubusercontent.com`, repository
   `wnzn/metro`, `refs/heads/main`, the exact release SHA, and `push`.
   The signed annotations bound revision, version `v0.7.3`, source URL
   and ref to the digest.

**Limits.** No publication verification failed. The checks did not run
the downloaded installers, binaries or containers, download image layers,
or independently assess native code signing. Windows CI was unattended
and macOS CI headless. No claim is made about native Windows use by a
person, a Mac GUI launch, WebView download staging, physical microphone
input or playback, OS notification delivery, production auth, real vendor
accounts or pretrained media ranking quality.

**Release record checks.** The packaging suite ran 305 tests (23 skipped);
the release-signature suite ran 18 with pinned Cosign (none skipped).
Both passed, as did `git diff --check` and the Markdown link checks.
The GitHub API lookups and asset download confirmed the release, PR,
Actions and `IMAGES.txt` links.

## Published: Metro 0.7.2 (2026-11-30, GitHub release v0.7.2)

The stable [Metro 0.7.2 release](https://github.com/wnzn/metro/releases/tag/v0.7.2)
was published at `2026-11-30T19:15:11Z` (marked latest, neither draft nor
prerelease). The remote tag points to `df93255e8a1720aabc5a2c14f2654aafcaeac8f4`,
the merge of [PR #35](https://github.com/wnzn/metro/pull/35) at
`18:46:55Z` (PR head `c2ed22afa15f96df594747792145b02591b7862d`).
The `ci.yml` push to `main`, [run 46488069433](https://github.com/wnzn/metro/actions/runs/46488069433),
passed on attempt 1 (`18:47:01Z` to `19:15:14Z`). See the
[0.7.2 guide](released-0.7.2.md) for shipped changes.

**Release CI.** `metro-ci-linux-docker-services-2` ran `rust`,
`containers`, `release / runner-linux` and `release / desktop-linux`;
`metro-ci-macos-arm64` ran `release / desktop-macos`. Other jobs ran on
GitHub-hosted runners.

- `workflows`, `release-policy`, `packaging`, `desktop` (NSH check and
  headless tests), `rust` (formatting, strict Clippy, locked workspace
  tests and E2E fixtures) and both container jobs passed. The amd64 job
  reported Landlock ABI 8 and passed 10 web app checks in headless
  Chrome. The arm64 job checked the web app and notices and ran the
  integrated arm64 smoke.
- `release / meta`, `release / ui`, all three desktop packages and the
  Linux runner package passed. The Mac installed-app check used the
  headless path (`launchctl managername: System`); it did not open a
  window. Native Windows jobs used unattended fixtures. The unsigned
  MSI preview job (runner label `windows-2025`) installed into a
  chosen folder, matched the payload, ran the bundled server and
  uninstalled. The native MSI lane passed upgrade, repair, refused
  downgrade, uninstall and standard-user fixtures.
- The publishing jobs authorized and tagged the exact commit, assembled
  assets, built and smoked the server and runner image archives on
  native amd64 and arm64, and checked the weight-free amd64 media image
  and offline reference worker. They published and signed the images,
  signed and checked the assets, and checked GitHub's uploaded digests
  before publishing the release.

The release push skipped `package-smoke`, `release / windows-update-builds`,
`release / windows-distribution / updates`, `release / assets` and
`publish / windows-sign`.

**Final PR CI.** [Run 46485350077](https://github.com/wnzn/metro/actions/runs/46485350077)
passed on attempt 1 at the PR head (`18:32:07Z` to `18:45:53Z`). Workflow,
packaging, desktop, Rust and both container jobs passed. Package smoke
passed on Linux, Windows and macOS, including the Windows debug test job,
unsigned MSI preview, and native script and MSI update fixtures: script
commit/rollback, MSI failure/retry and a killed helper. `release-policy`,
`release` and `publish` were skipped.

**Local native fixture evidence, not publication tests.** The
[integrated gate](#local-metro-072-integrated-gate-2026-12-01) used a
test-only GTK/WebKitGTK assembly under Xvfb: a scripted agent opened,
read, typed into and clicked a controlled loopback page, and read its
console; independent requests confirmed the input and click. Expand and
Restore preserved the applied state. Separately, the final PR head
passed all 1,215 headless NSH tests across 93 files. Its locally assembled
Linux archive, using the previously checked Rust binaries, opened a
native window under Xvfb, started its bundled server, created a database,
answered `/healthz` and shut down cleanly. The matching web build passed
10 headless browser checks with `--shm-size=1g`;
the first run had 9 passes and a console-check failure
(`net::ERR_INSUFFICIENT_RESOURCES`). Logs are under
`~/.cache/metro-071/scratch/gate-072-final`. The
[device voice checks](#source-only-voice-on-this-computer-2026-11-30-local-voice-lane-local)
used a loopback endpoint and connector workers, not packaged desktop
pairing, physical audio or a real speech provider.

**Assets (22).**

| File | Verification |
| --- | --- |
| `Metro-0.7.2-linux-x64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle |
| `Metro-0.7.2-macos-arm64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle; app ad hoc signed, not notarized |
| `Metro-0.7.2-windows-x64.zip` + `.sha256` | Signed manifest; no Authenticode |
| `Metro-0.7.2-windows-x64.unsigned-preview.msi` + `.sha256` | Signed manifest; no Authenticode |
| `Metro-runner-0.7.2-linux-x64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle |
| `install-metro-linux.sh`, `install-metro-macos.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Signed manifest; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Signed manifest |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest, using the signed manifest's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.7.2/IMAGES.txt):

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.7.2` | `sha256:960dc5c31cd60f6c0a426896624e7165c7feed6d2d84991de484c537b282aa96` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:73bae1c51a7678dcae8a2be0b2a9019b2a2f3f2148b40e2eaf140083136de1c9` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:6430eb3d399e5e5f42e13794657f0f1e859584e4d8321dc0eb02a956efe8f29e` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.7.2` | `sha256:52b9026b3a7ded705b7e815699d4c8a0b6ed5973a06b6d68b0b16633274e4b76` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:abf000aeeb33e21d0f02fa2646cb98631c219a17bbbfa93dc2ca709abe2198c6` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:815b58086ac18429f4c4a662bdc9a0892d63cb7f5460e294bd1e07be456ce99e` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.2` | `sha256:3ded8e7c8c5c0da30b598d519ab42830d112b2f5671692a871a7851bad0307b4` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:d11c206bfc7bcf531bc48025038bd4a7b0a7fd56d5f8a765652b3ec12cb95703` | `linux/amd64` |

**Independent publication checks (read-only).** Downloads went into a
new scratch directory, with tools and logs separate.

1. Checked GitHub's `/releases/latest` and `/releases/tags/v0.7.2`,
   `git ls-remote origin 'refs/tags/v0.7.2*'`, `gh pr view 35`, and
   both Actions runs, job records and native fixture logs.
2. `gh release download v0.7.2 -R wnzn/metro -p '*'` downloaded all
   22 assets. Python `hashlib.file_digest` matched every filename and
   SHA-256 to the tag endpoint's `.assets[].digest`.
   `sha256sum --strict -c SHA256SUMS` passed all 17 entries, and
   `sha256sum --strict -c` passed all five sidecars.
3. Installed checksum-pinned Cosign **v3.1.4** with
   `sh packaging/release-signatures/install_cosign.sh <cosign>`. Ran:

   ```sh
   python3 -I packaging/release-signatures/release_signatures.py verify \
     --version 0.7.2 --revision df93255e8a1720aabc5a2c14f2654aafcaeac8f4 \
     --cosign <cosign> --directory <downloads>
   ```

   The verifier passed for `SHA256SUMS` and the three tarball bundles,
   with the GitHub Actions OIDC issuer,
   `sign-release-assets.yml@refs/heads/main` identity, source repository
   and ref, top-level `ci.yml`, push trigger, exact release commit and
   archive version. `cmp` matched the downloaded Linux desktop installer
   to the script at the tag; `tar -tzf` found `notify.wav` in both native
   and NSH locations in the Mac archive.
4. `docker buildx imagetools inspect --raw` (Buildx v0.38.0) fetched the
   three indexes by tag and by digest; the bytes matched. Independently
   hashed all three indexes and five platform manifests and checked the
   indexes' platform-to-digest mappings against `IMAGES.txt`.
   `cosign verify` used the flags from `release-images.yml`: signer
   `https://github.com/wnzn/metro/.github/workflows/release-images.yml@refs/heads/main`,
   issuer `https://token.actions.githubusercontent.com`, repository
   `wnzn/metro`, ref `refs/heads/main`, exact release SHA and `push`
   trigger, with signed revision, version `v0.7.2`, source URL and ref
   annotations. `packaging/image_release.py check-signatures` checked
   each result against the digest and annotations: one signature per
   digest passed, eight total.

**Limits.** No publication check failed. These checks did not run the
downloaded installers, binaries or containers or independently test
Authenticode. Windows CI was unattended and macOS CI headless. The
Linux GUI fixture was containerized, not a physical desktop. No claim
is made about native Windows use by a person, a Mac GUI launch, native
WebView downloads, agent browser actions on macOS or Windows, real
microphone input or audio playback, OS notification delivery, production
auth, real vendor accounts or pretrained media ranking quality.

**Release record checks.** `python3 -B -m unittest discover -s packaging`
ran 305 tests (23 skipped); `METRO_TEST_COSIGN=<cosign v3.1.4> python3 -B
-m unittest discover -s packaging/release-signatures` ran 18 (none
skipped). Both passed, as did `git diff --check` and the local Markdown
link and heading-anchor checks. The GitHub API lookups and asset download
confirmed the release, PR, Actions and `IMAGES.txt` links.

## Local Metro 0.7.2 integrated gate (2026-12-01)

The clean `5e4e26c` candidate was **blocked locally**, not released. Rust
formatting, strict workspace Clippy and the five-binary build passed.
The locked Rust workspace suite finished with 1,550 passed, 4 ignored
and one failure: `archiving_needs_read_access` expected 400 when a
readable top-level room was archived, but the server returned 204.
The isolated rerun reproduced it. The separate Docker runner suite
passed all 7 tests.

NSH 0.6.1 type checking and the headless suite passed (93 test files,
1,215 tests). The Windows GNU cross-check passed; it did not run Windows
natively. Python E2E suites used frozen debug binaries and local
fixtures. The Meta Agent suite failed its first attempt and passed
with the same binaries on rerun; the cause wasn't established. The
library reference suite couldn't start the host-built server in its
container (`GLIBC_2.38` missing), then passed with a separate Bookworm
release build and synthetic text and PNG fixtures, without pretrained
weights. The update suite passed using a separate fixture-enabled build.

Packaging tests reported 297 passed and 8 skipped, release policy 27
passed, local signature fixtures 18 passed, Windows signing fixtures
41 passed, and ops fixtures 34 passed. The policy and a compiled
release-mode server still reported **0.7.1**, even though the Linux
UI package was explicitly built as 0.7.2. Both the server image's
`web-notices` stage and Linux desktop archive assembly rejected the
missing Lucide attributions for `inspector/expand.svg` and
`inspector/restore.svg`. Neither final artifact was produced. The
fallback NSH web bundle, without staged notices, passed 9 of 10 browser
tests; `/licenses/NOTICES.txt` returned 404. Admin browser mocks passed
all 31 tests, and the fallback real-server admin smoke passed all 4.

The merged native Linux GTK/WebKitGTK app **did drive a real page** in
a container under Xvfb, using a local controlled site added in Settings,
an explicit **Allow for this run** approval, and a scripted model. The
model received results for open, snapshot, type, click, snapshot and
console. Independent site requests confirmed both input and click;
the canary didn't appear in room events. Expand and Restore preserved
the applied state. This used a test-only assembly, not the failed
release package. Fallback startup and shutdown also passed under Xvfb
with the browser harness's WebKit container setting; that does not
verify physical audio or other native platforms.

### Targeted rerun on the release fixes (`740e28a`)

- `cargo test --locked --offline -p metro-server --test archive --test
  thread_deletion` passed 3 archive and 6 room/thread tests. The corrected
  fixture confirms a non-owner member can archive and unarchive a readable
  room privately, while an outsider (even an org admin) gets 404. The
  filtered `cargo test --locked --offline -p metro-server --lib archive`
  passed 5 tests, including the archive migrations. The full workspace
  suite was not rerun.
- `cargo fmt --all --check` and `git diff --check` passed.
  `python3 -I packaging/release_policy.py version` returned
  `version=0.7.2`, `prerelease=false`. After the version bump was committed,
  all 27 release-policy tests passed and packaging discovery reported
  297 passed, 8 skipped (MSI tooling and real macOS runtime). An earlier
  run against the uncommitted bump failed the same-version policy fixture:
  it compares the working version against `HEAD`.
- The production Dockerfile's `web-notices` target built with the pinned
  NSH toolchain. The combined notice included the two verified
  `lucide-static` 1.84.0 entries. The web browser suite passed all 10
  checks, including `/licenses/NOTICES.txt`, using the extracted web
  stage and the freshly built Bookworm 0.7.2 server. The final server
  image was not rebuilt.
- Fresh Bookworm release binaries and a fresh NSH 0.6.1 Linux UI build
  produced `Metro-0.7.2-linux-x64.tar.gz` with the normal desktop
  packager. The checksum and all 119 `RELEASE.json` file hashes matched;
  the packaged Lucide notice included both SVGs. The packaged NSH
  manifest and TUI reported 0.7.2. The packaged server answered
  `/healthz` and advertised `current=0.7.2`, `channel=release` at
  `/v1/server/update` with update checks disabled. This was local artifact
  verification, not a packaged GUI run or publication.
- The NSH 0.6.1 `PageRenderer.test.tsx` and `Pages.test.tsx` suites
  passed 13 and 53 tests respectively, including block edit hover,
  keyboard focus and touch, and responsive gutters.

Raw gate logs are in `~/.cache/metro-071/scratch/gate-072` and the
targeted rerun logs and artifacts in `~/.cache/metro-071/scratch/fixes-072`.

## Source verification: sidebar menus and room lifecycle (2026-11-30)

Local verification for the 0.7.2 source, not a release result.
`cargo test -p metro-server --lib --test thread_deletion` passed:
512 library tests (one benchmark ignored) and six integration tests,
including the 0.7.1 Archive migration, room archive per member,
unarchiving on a new message, room and thread cleanup, run cancellation,
and a deleted room's schedule pausing and notifying its owner.
`cargo fmt --all -- --check` and
`cargo clippy -p metro-server --all-targets -- -D warnings` passed.

With NSH 0.6.1, `nsh check` and the targeted headless desktop tests covered
menu roles and order, keyboard and touch thread actions, archiving and
opening a room, room rename and cascade confirmation, and Page list and
sidebar actions. Two native Linux GTK/Xvfb visual checks inspected the
owner and member room menus, the Pages list menu and the Chat thread
menu in light and dark, using the local visual-fixes harness and a fake
server. Native macOS and Windows were not exercised.

## Published: Metro 0.7.1 (2026-11-30, GitHub release v0.7.1)

The stable [Metro 0.7.1 release](https://github.com/wnzn/metro/releases/tag/v0.7.1)
was published at `2026-11-30T13:52:25Z` (marked latest, neither draft nor
prerelease). The remote tag points to `f2922a49d5f6f277bd5b5a7667383368bcb2ff48`,
the merge of [PR #33](https://github.com/wnzn/metro/pull/33) at
`13:16:19Z` (PR head `442cafe9797adcd4463ee1091711c60a1b6c9c4c`).
The publishing `ci.yml` push to `main`, [run 46426721245](https://github.com/wnzn/metro/actions/runs/46426721245),
passed on attempt 1 (`13:16:23Z` to `13:52:30Z`). See the
[0.7.1 guide](released-0.7.1.md) for shipped changes.

**Release CI.** `metro-ci-linux-docker-services-2` ran `rust`,
`containers`, `release / runner-linux` and `release / desktop-linux`;
`metro-ci-macos-arm64` ran `release / desktop-macos`. All other jobs that
ran used GitHub-hosted runners. Successful jobs included:

- `workflows`, `release-policy`, `packaging`, `desktop` (`nsh check`
  and headless tests), `rust` (formatting, strict Clippy, locked
  workspace tests and end-to-end fixtures), and both `containers` and
  `containers-arm64`. The former reported Landlock ABI 8 and ran the
  web app in headless Chrome; the latter checked the web app and notices
  in the arm64 server image and ran integrated arm64 smoke checks.
- `release / meta`, `release / ui` and all three desktop packages plus
  the Linux runner package. The macOS gate checked the staged
  `notify.wav` and passed the installed-app headless check; it reported
  `launchctl managername: System`, so it did not open a window. The
  Windows release tests used native Windows with deterministic fixtures.
  On `windows-2025-vs2026`, the unsigned MSI preview gate installed into
  a chosen folder, checked the payload, ran the server and uninstalled.
  Unattended MSI fixture tests covered upgrade, repair, refused downgrade
  and uninstall.
- `publish / authorize` followed both verification and release builds.
  The publishing jobs tagged the commit, assembled the assets, built and
  smoked the exact server and runner archives on native `linux/amd64`
  and `linux/arm64`, and checked the weight-free `linux/amd64` media
  image and offline reference worker. The jobs then published and
  signed the images, signed and checked the assets, and verified
  GitHub's uploaded digests before publishing the release.

The push skipped `package-smoke`, `release / windows-update-builds`,
`release / windows-distribution / updates`, `release / assets` and
`publish / windows-sign`.

**Final PR CI.** [Run 46424577721](https://github.com/wnzn/metro/actions/runs/46424577721)
passed on attempt 1 at the PR head (`13:03:36Z` to `13:15:04Z`). The
workflow, Rust, desktop, packaging and both container jobs passed. The
package-smoke jobs passed on Linux, Windows and macOS, including the
Windows debug test job and the in-app script and MSI update fixtures.
The update jobs exercised commit/rollback, failure/retry and a killed
MSI helper. `release-policy`, `release` and `publish` were skipped.

**Assets (22).**

| File | Verification |
| --- | --- |
| `Metro-0.7.1-linux-x64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle |
| `Metro-0.7.1-macos-arm64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle; app ad hoc signed, not notarized |
| `Metro-0.7.1-windows-x64.zip` + `.sha256` | Signed manifest; no Authenticode |
| `Metro-0.7.1-windows-x64.unsigned-preview.msi` + `.sha256` | Signed manifest; no Authenticode |
| `Metro-runner-0.7.1-linux-x64.tar.gz` + `.sha256` | Matching `.sigstore.json` bundle |
| `install-metro-linux.sh`, `install-metro-macos.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Signed manifest; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Signed manifest |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest, using the signed manifest's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.7.1/IMAGES.txt):

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.7.1` | `sha256:861dd00104e3ca223d2ec2402d09bf864bcc2ac66e8f55aefc0a86762867d42d` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:36f0af76b7c4bd7735f70976b8618abee8144aeb9efaa3ec9767431a0540492c` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:b393f76bd22bac3a7de5de626c9d70ed318a3bb144db2eb9ffec7ecf9a4cb394` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.7.1` | `sha256:e816dd8a42a6233f9f28256af58c98fdba0bd4c3080c6ad39023f7d5f5a83cb4` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:9f1f3d9700d1384b86e2d9e1ba03cd36baa4894d2f112557e944a2c124a5a916` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:4bcd2b26c1d2d26ae244e9c96d626a79f4c1562265d60b8cf07b7eaa0851df59` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.1` | `sha256:3ec638c6fa9ca23701f964d97fddbec918731826326a01e5d944cd0ebd2d55de` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:b7b142003b9cfafd0266d6e50a1ab763df26f08403a1e5c40ffaf147c36ee82c` | `linux/amd64` |

**Independent publication checks (2026-11-30, read-only).** Downloads
went into a new empty scratch directory, with tools and logs kept separately.

1. Checked `gh release view v0.7.1`, the `/releases/latest` and
   `/releases/tags/v0.7.1` GitHub REST endpoints, `git ls-remote`
   for `refs/tags/v0.7.1` (and its peeled form), `gh pr view 33`,
   and the two Actions runs and their job records. Read the macOS,
   Windows and Linux container job logs for the native CI evidence above.
2. `gh release download v0.7.1 --repo wnzn/metro --pattern '*'`
   downloaded all 22 assets. Computed SHA-256 with Python
   `hashlib.file_digest` and matched every filename and digest against
   the REST tag endpoint's `.assets[].digest`. The installed
   `gh release view` did not return digest fields; the REST endpoint did.
   `sha256sum --strict -c SHA256SUMS` passed all 17 entries, and
   `sha256sum --strict -c` passed each of the five `.sha256` sidecars.
3. Installed checksum-pinned cosign **v3.1.4** with
   `sh packaging/release-signatures/install_cosign.sh <cosign>`. Ran:

   ```sh
   python3 -I packaging/release-signatures/release_signatures.py verify \
     --version 0.7.1 --revision f2922a49d5f6f277bd5b5a7667383368bcb2ff48 \
     --cosign <cosign> --directory <downloads>
   ```

   The verifier passed for `SHA256SUMS` and the three tarball bundles,
   using public Sigstore trust roots. It checked the GitHub Actions OIDC
   issuer, the `sign-release-assets.yml@refs/heads/main` signer, the
   source repository and ref, the top-level `ci.yml` and push trigger,
   the exact source and workflow commits, and each archive's release version.
   A read-only `tar -tzf` also found `notify.wav` in the native and NSH
   resource locations of the macOS archive. `cmp` matched the downloaded
   Linux desktop installer to `packaging/install-metro-linux.sh` at the tag.
4. `docker buildx imagetools inspect --raw` (Buildx v0.38.0) fetched each
   version index by tag and digest. The bytes matched and hashed to the
   listed digests. Each index had exactly the platforms and manifest
   digests in `IMAGES.txt`; each platform manifest was fetched by digest
   and independently hashed. For each of the eight digests, `cosign
   verify` used the flags in `release-images.yml`: signer
   `https://github.com/wnzn/metro/.github/workflows/release-images.yml@refs/heads/main`,
   issuer `https://token.actions.githubusercontent.com`, repository
   `wnzn/metro`, ref `refs/heads/main`, exact release SHA and `push`
   trigger, and the signed revision, version (`v0.7.1`), source URL and
   source-ref annotations. `packaging/image_release.py check-signatures`
   checked each JSON result against the expected digest and annotations;
   exactly one signature per digest passed.

**Limits.** This publication check did not run downloaded installers,
binaries or containers, or independently test Authenticode. The Windows
CI was unattended and the macOS CI headless. No claim is made about
physical microphone capture or audio playback, OS notification delivery,
native WebView downloads or live agent browser operation, manual native
Windows use, a macOS GUI launch, or real vendor accounts and sign-ins.
The [GTK repaint finding](#source-only-gtk-webview-repaint-follow-up-2026-11-30-local)
below is a fixture result, not a platform-wide pass.

**Local release record checks.** With `TMPDIR` in the dedicated scratch:
`python3 -B -m unittest discover -s packaging` ran 305 tests (23 skipped);
`METRO_TEST_COSIGN=<cosign v3.1.4> python3 -B -m unittest discover -s
packaging/release-signatures` ran 18 (none skipped). Both passed.
`git diff --check` and the new local link and heading-anchor checks passed.
GitHub API lookups and the asset download confirmed the new external
release, `IMAGES.txt`, PR and Actions links.

## Source only: voice on this computer (2026-11-30, local-voice lane, local)

In the source, not released (planned for 0.7.2). Branch `feat/local-voice`
from `5dcb324` (Metro 0.7.1), on Linux x64, with NSH 0.6.1:

- `cargo fmt --all -- --check` and `cargo clippy --locked -p
  metro-model-protocol -p metro-server -p metro-connector -p metro-desktop
  --all-targets -- -D warnings`: clean.
- `cargo test --locked -p metro-server --no-fail-fast`: every test binary
  passed (the library 516, 1 ignored). This includes the catalog
  (`device-transcription`, `device-speech`, and both server custom voice
  entries listed with `usable: false` when no URL is approved), the relay's
  voice tests (each kind runs only its own operation, round trips, an
  offline device failing at once without fallback, the voice bounds not
  raising any other operation's, the pending-audio budget, and a borrowed
  connection rechecked when the device claims the job and again when it
  answers) and `tests/body_limits.rs` (a 3 MiB `complete` result is still
  refused).
- `cargo test --locked -p metro-connector -p metro-model-protocol`: all
  passed (`tests/desktop_local.rs` with `METRO_SERVER_BIN` set to the built
  server).
- `python3 -B tests/e2e/local_voice.py`: a real `metro-server` and two real
  `metro-connector` workers (one per kind) against a loopback stand-in of an
  OpenAI-compatible audio server: transcription with a key kept on the
  device and a WAV over 4 MiB; speech with no key and an MP3 over 2 MiB as
  base64; `/models` listed for one and reported as failed (not replaced)
  for the other; both answering `503` while the device was offline; Space
  sharing, refusal outside the Space and after leaving it; no key, URL,
  token or voice payload in the database or API answers. Passed.
- `nsh check`: clean. `nsh test` on
  `src/features/voice/VoiceConnections.test.tsx` (5, new),
  `src/features/voice/Voice.test.tsx` (21), `providerGroups.test.ts` (14),
  `ModelConnections.test.tsx` (18), `device/Device.test.tsx` (9),
  `WebAppCopy.test.tsx` (3) and `RoutingSettings.test.tsx` (13): all
  passed. The desktop tests use a fake launcher bridge and server.
- No schema change, so no database upgrade test was needed.

**Not demonstrated:** a real Whisper or text-to-speech server, the desktop
launcher (rather than the `metro-connector` CLI) serving a voice job end to
end, pairing in a packaged desktop app, real recording or playback, and any
platform other than Linux.

## Source only: Agent browser on Linux GTK (2026-11-30, local)

**Result: the agent browser doesn't work on the stock NSH 0.6.1 Linux
GTK/WebKitGTK runtime.** It stops at browser host registration, before
`browser_open` or any origin approval.

- **What ran.** A clean detached checkout at `5dcb324` (the 0.7.1
  release's commit plus docs only), with `metro-server` and
  `metro-desktop` built locally (`cargo build --locked`). The untouched
  `apps/desktop` tree was packaged with `nsh 0.6.1 (2f51d86)` and the
  stock native `ui/Metro` renderer. This is a local build of the released
  source, not the GitHub archive.
- **Real and fixture parts.** Real: Metro's server and launcher, the
  stock native renderer, GTK `4.18.6+ds-2` and WebKitGTK
  `2.54.0-1~deb13u3`, and X11 mouse and keyboard input through the actual
  UI (sign-in, open the room, open the Web tab). Fixture: a Debian
  container with Xvfb and Openbox (not a physical Linux session), a fresh
  loopback server and account per case, a loopback test site, and a
  scripted loopback OpenAI Chat Completions model. No fake WebView, fake
  claim client or capability override.
- **Agent runs.** The Space agent's allowlist was `["browser"]`. Two
  cases: `METRO_BROWSER_DEV_ORIGINS` set to the site's exact origin, and
  unset. In both, `GET /v1/browser/prefs` said `online: false`, the model
  was offered only `react_to_message` (no `browser_*` tool), there was no
  approval and no browser activity, and the site got no request. The
  model's prompt said: "Development browser testing needs the
  requester's configured Metro desktop app online. No such app is
  available for this run."
- **Cause.** A minimal NSH app with the identical renderer (SHA-256
  `0a382b9e76ae45b5a28afc7d9ba0ea169e8390c8a21b94e74874907907d6d517`)
  reported `{"available":true,"evaluateAvailable":false}` in the same
  runtime. 0.7.1's desktop requires both before claiming, so it never
  claimed. Not a failed approval, navigation error or the stale-frame
  problem above.
- **Manual control.** Afterwards, typing the URL in the real Web tab
  loaded the site in WebKitGTK; typing text and clicking its button
  changed the page, and the site recorded the request. These were human
  X11 actions, not browser tools.
- **Not covered.** macOS, Windows, other NSH runtimes, a physical Linux
  session, and the published archives.

### NSH message-bridge probe (local, no Metro code)

A standalone NSH probe app, not Metro, in the same container setup
(GTK 4.18.6, WebKitGTK 2.54, Xvfb and Openbox, a loopback test site).
It ran the stock NSH 0.6.1 renderer (same SHA-256 as above) and the
official NSH 0.7.2 archive (`0c29b5e`, checked against its release
digest).

- On both, `WebView.available()` was true, `evaluateAvailable()` and
  `inputAvailable()` false, and `evaluate` rejected with
  `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
- Scripts injected with `ref.injectJavaScript` read the title, changed
  an input, fired a synthetic input event (the page saw
  `isTrusted=false`), clicked a button and read console output from a
  document-start hook. Answers came back through
  `window.nsh.postMessage` → `onMessage` intact up to 2 MiB in single
  samples; no maximum was established.
- It worked with the view visible, hidden under `display:none` and shown
  again, and after loading another page and going Back. An old
  document's timer fired after Back (back/forward cache), so a reply
  can't be matched by URL alone. Unmount and app suspension weren't
  covered; nor were macOS, Windows or a physical Linux session.

### Agent browser in the source (0.7.2): live native gate on Linux GTK (2026-11-30/12-01, local)

In the source, not released. The desktop reports `supported` on each
claim, independently of `configured`: the web view shows pages and a
real off-screen `about:blank` view answered the message-bridge
handshake. The bridge is the only transport and never uses `evaluate`.

**Result: on stock NSH 0.6.1 Linux GTK/WebKitGTK the agent drives a real
page.** Final run on `ef6bdc2` (local build of the source; container
`metro-archive-x11wm:local`, GTK `4.18.6+ds-2`, WebKitGTK
`2.54.0-1~deb13u3`, Openbox `3.6.1-12+b2`, Xvfb 1440×920; packaged with
NSH 0.6.1 `2f51d86`, stock renderer SHA-256 `0a382b9e…d907d6d517`; a
real `metro-server`, a loopback site and a loopback scripted OpenAI
Chat Completions model; `METRO_BROWSER_DEV_ORIGINS` unset and checked
absent; X11 input only; the bearer token in no log or evidence file):

- Signed in, the server reported `status: no_sites` (so the app's
  device check passed, not `unsupported`). Adding the site in
  **Settings → Web search → Agent browser** turned it **Ready** there and
  `ready` on the server.
- A room message to the Space agent (allowlist `["browser"]`) was
  offered all seven `browser_*` tools. The real relayed approval showed
  the full origin with **Allow for this run** and **Don't allow** (no
  Always: the site was listed); it was clicked. The new agent tab
  mounted and loaded only then.
- The model received six tool results in order: `browser_open` (page and
  title), `browser_snapshot` (refs for the field and button, `INITIAL: not
  clicked`), `browser_type` and `browser_click` ("Action completed."),
  `browser_snapshot` (the typed value and `APPLIED: …`) and
  `browser_console` (`fixture-page-loaded`,
  `fixture-button-clicked: …`), each in a `web-data` block. The site
  independently logged one WebKit page load, the input event and the
  click. `verify.py` passed on that agent sequence; the typed canary
  isn't in the transcript.
- Manual X11 checks after it, not part of `verify.py`: with three tabs,
  typing and clicking in the shown tab reached only it (the site logged
  it; the later-mounted hidden tab stayed `INITIAL`). After resizing the
  window from 1440 to 860 while the browser was hidden, the shown and a
  hidden tab both reflowed to the sheet's width. Expand filled the
  conversation area and Restore returned it; no page reloaded (one load
  per tab). With the site removed (another listed), a second request
  showed **Always allow this site**; it approved and that run drove the
  page the same way.

Earlier runs on this branch (same setup) found and checked fixes:
`914ce7a`: approved, but `browser_open` loaded nothing (a `load()` on a
just-attached view never reached the site); new agent tabs now start at
the URL. `aec6ab9`: the six-step gate passed; **Always allow this site**
added the origin to the list, approved, and a second run drove the page;
**Don't allow** gave `deny`, no request, and the model was told to open
an approved page; the keyboard resize handle took the inspector past
600 points to the window's limit with the page reflowing (an `xdotool`
pointer drag of the handle didn't register). `1676eb2` and `c3d77a5`:
a page resized while `display:none` kept its old viewport; hidden tabs
and the hidden layer now stay laid out at size. `fefb553`: the gate and
the three-tab and resize checks passed before the last review fixes.

**Checks on the final tree** (`ef6bdc2`; the server is unchanged since
`3e22462`): `nsh check`; the full desktop suite (`nsh test`, 1197 passed);
`cargo fmt --check`, strict `clippy -p metro-server --all-targets` and
the full `cargo test --locked -p metro-server` (930 passed) on
`3e22462`.

Reviews: Opus 5.5, then Astra 6.2 (OpenChamber subagents), each
repeated until both passed.

Not verified: macOS, Windows, a physical Linux session, a pointer drag
of the resize handle, and screen-reader behaviour of the hidden tabs.

## Source only: Covered transcripts and Linux inspector Escape (2026-11-30, local)

- NSH 0.6.1 `nsh check` passed. The Voice, Notifications, Inspector and
  ChatView suites passed 21, 8, 39 and 32 tests respectively. Stand-ins
  verified that the narrow Linux cover cancels delayed automatic speech,
  never sends covered Chat or Space replies for synthesis, and starts a
  fresh baseline on uncover. A covered Space message stays unread and
  eligible for the notification sound until the transcript is revealed;
  the wide inspector leaves read and suppression behavior unchanged.
  The three narrow Chat cases sent Escape and retained their drafts.
- Native GTK/Xvfb with a fake Metro API and launcher bridge: Chat and
  Space layout checks passed at 720×740 and 1440×900 in both themes.
  The composer stayed available; the narrow transcript was hidden and
  the wide transcript remained visible. No physical audio device, real
  speech provider, OS notification delivery or live agent browser was tested.

## Source only: GTK WebView repaint follow-up (2026-11-30, local)

- Compared the same manual tab on `14962a1` and `a6d0195` in the native
  NSH 0.6.1 GTK/WebKitGTK Xvfb fixture. Without hiding the inspector,
  address entry, Back, Forward and Reload all updated the native URL and
  title, the page's own heading, and the window and X11 pixels at 1440×900
  in both themes. The merged build also passed at 720×740; the old
  dialog masked the page there even though navigation completed.
- After hiding and restoring the same WebView, document and history
  changes still completed, but both captures showed the first page at
  1440×900 on either revision and at 720×740 on the merged build.
  The same symptom reproduced without logging in Metro's handlers and in
  a standalone NSH WebView with no Metro code. Disabling WebKit's DMA-BUF
  renderer in the fixture did not resolve it. No production workaround or
  browser policy change was made. Whether it occurs outside this
  Xvfb/Linux fixture remains unverified.

## Source only: Archive on Linux without a window manager (2026-11-30, local)

- Reproduced on `ec9e7e7` with both `nsh test App.tsx --target linux`
  and the packaged GTK UI started by the actual Metro launcher. Bare
  Xvfb gave Metro X11 keyboard focus, but a scratch-only lifecycle
  label showed `inactive`. Both clients stayed on **Loading Archive…**
  and a loopback relay saw zero Archive GETs, even though the fixture
  server returned HTTP 200 and all three items to a direct authenticated
  request. With Openbox on the same Xvfb display setup, the unmodified
  steps and packaged UI loaded normally.
- The fix does one initial read when the window is visible and inactive,
  without starting periodic refresh there. With the fix, the packaged
  UI on bare Xvfb made exactly one `GET /v1/archive` (200, Chat thread,
  Space and Page) and made no further Archive request over an 11-second
  inactive interval. The native steps also passed there with one GET.
- Visually checked the fixed package in dark and light at 1440×900 and
  720×820: the three rows, **Open** and **Unarchive** remained visible.
  Under Openbox, minimizing stopped Archive reads during an 11-second
  wait and restoring triggered another HTTP 200 immediately. Moving
  X11 focus to a visible `xmessage` window without minimizing still
  allowed one timed read, before and after the fix; X11 focus is not
  interchangeable with NSH's lifecycle.
- `nsh check` and `nsh test src/features/Archive.test.tsx` passed (6
  tests); with the new test on the unmodified UI, only that test failed,
  stuck on **Loading Archive…**. The test also checks that the active
  state starts polling and that the background state stops it.
- Debian 13 x86-64, GTK 4.18.6, NSH 0.6.1; an offline Xvfb container
  with a disposable local server database and no model or external
  network. Only the NSH UI was repackaged; the launcher and `d603c76`
  server were reused. The launcher connected to the fixture as a
  server, not through **Use locally**. No release installer was used.

## Source only: Metro 0.7.1 release preparation (2026-11-30, local)

- On `a6d0195` plus the version bump, `packaging/release_policy.py version`
  reported `version=0.7.1` and `prerelease=false`. Offline Linux
  `cargo metadata --locked` resolved all 10 workspace packages at 0.7.1.
  `cargo fmt --all --check`, `nsh check` (NSH 0.6.1), the workflow SHA
  pin check and `actionlint` 1.7.12 all passed. The packaging unittest
  suites passed: release policy (27), release workflows (35), asset
  names (19), package (18; 1 MSI case skipped without `METRO_MSI_TOOLS`),
  CI change classification (29) and runner routing (10).
- The earlier M1 run at `d603c76` passed 1,533 Rust tests (4 ignored) and
  strict Clippy; the unchanged desktop at that tip had passed 1,149 NSH
  tests at `bc08649`. Those runs are not a test of rebuilt 0.7.1 release
  binaries. The screenshot runs reused the frozen M1 server and runner
  with the 0.7.1 client source, local fixture data and throwaway accounts.
- The [screen captures](released-0.7.1.md#screenshots) show the item picker,
  authenticated inline preview, Notifications and Voice on the native
  Linux GTK 4 host under Xvfb. Six scenario runs produced 20 captures,
  visually checked at 1440×900 and 720×820 in light and dark. The image
  rendered in both themes; some settings extend below the fold at the
  narrow width. Archive is shown in Chromium from the packaged NSH web
  build against the real loopback server. All four light/dark captures
  at 1440×900 and 390×844 displayed the archived Chat thread, Space and
  Page with no horizontal overflow. The native NSH steps host stayed on
  “Loading Archive…” despite X11 focus, so no native Archive pass is
  claimed here.
- No physical microphone or speaker, voice provider, OS notification
  delivery, Windows/macOS GUI, installed 0.7.1 desktop package or server
  image was tested in this lane. The test host has no desktop launcher
  microphone bridge or notification service. Embedded-browser images
  are omitted; same-tab repaint is a separate check. No tag, push,
  signing or publication.

## Source only: Linux WebView and Chat thread focus (2026-11-30, local)

- NSH 0.6.1 native Linux host, Debian 13 x86-64, GTK 4.18.6 and WebKitGTK
  2.54.0 under Xvfb: four passes, at 720×740 and 1440×900 in both Metro
  themes. The app used a fake Metro API and launcher bridge; its actual
  WebViews loaded local HTTP fixture pages. Window captures and independent
  X11 captures show the unstyled page. Window pixels show `#000000` on
  `#ffffff` even in dark Metro; an authored page kept `#f1ffe4` on `#15382d`,
  and a page declaring only dark `color-scheme` showed white on `#1e1e1e`.
  The inspector checklist hid the view; closing and reopening the inspector
  showed the same unstyled page without another request. These are first
  loads in separate manual tabs, not a same-tab history or reload gate.
- `nsh check` passed. `nsh test src/features/inspector/Inspector.test.tsx`
  passed 39 tests; `nsh test src/features/Archive.test.tsx` passed 5.
  The packaged web app, served by the Metro test server in Chromium 1208
  headless shell, passed `tests/e2e/webapp.browser-test.mjs` (10 tests).
  At 1280×800 the new regression verifies row → More by Tab with a visible
  focus stop, then opens Delete confirmation using the keyboard alone.
  A separate browser matrix at 390×844 and 1440×900 in light and dark
  passed 12 checks: no pointer and emulated touch skip the quick buttons
  and reach Delete through More; a fine pointer keeps both quick buttons
  visible at 24×24 on hover and focus.
- No native Windows/macOS, Wayland, physical touch, display/GPU matrix,
  native downloads or agent-run browser workflows were exercised.

## Source only: Incremental embedding dispatch (M1 final review, local)

- `cargo test -p metro-server --lib -- search:: device_relay:: providers::`:
  151 passed. A mock connector delayed its claim while messages were
  deleted, tombstoned or changed, or the narrower search scope was revoked.
  The tests checked the actual claim payload and that the cursor did not
  skip surviving messages. A loopback HTTP provider received only the
  reloaded batch after a change during provider preparation.
- `cargo test -p metro-server --test search --test agent_search --test device_relay`:
  12 passed. Formatting and diff checks passed.
- No native WebView download staging or cleanup was tested.

## Source only: Incremental message search (M1 re-review finding 3, local)

- `cargo test -p metro-server --lib search::`: 78 passed. The dispatch
  regression records the mock provider's inputs after deletion, anchor
  tombstoning and a text change, and checks cursor advancement when no
  messages survive.
- `cargo test -p metro-server --test search --test agent_search`: 5 passed.
  `rustfmt --edition 2024 --check` on the changed Rust modules and
  `git diff --check` passed.
- Preview documentation was checked against the source; no GUI check ran.

## Source only: Browser integration (2026-11-30, local)

- NSH 0.6.1: `nsh check` passed. `nsh test src/features/inspector/Inspector.test.tsx`
  passed 38 tests, including the manual address bar, new tab and reload
  controls, minimize and conversation transitions, browser Settings saves,
  web activity and external browser fallback. Headless NSH tests
  do not load a native page; `nsh test src/features/inspector/browser.test.ts`
  passed 15 tests with fake view refs, including foreground and local
  origin consent.
- `cargo fmt --all --check` and `cargo check --locked -p metro-server --tests`
  passed. `cargo test --locked -p metro-server --lib browser` passed 10;
  `--test browser` passed 1; `--test model_routing space_agents_are_owner_managed_and_member_readable`
  passed 1 (12 default tools, no browser).
- Native page state and download behavior, platform-specific input, and
  a configured desktop with a real development origin were not exercised
  here. The full milestone suite and review are separate.

### Browser findings 5 and 14 (local follow-up)

- `nsh check` and `nsh test src/features/inspector/browser.test.ts`
  with NSH 0.6.1: 17 tests passed. The view stand-ins cover local consent,
  foreground and takeover state, stale refs and navigation, and preserving
  all existing tabs when no slot is free.
- `cargo test -p metro-server --lib browser::tests`: 9 passed.
  `rustfmt --edition 2024 --check` on the changed Rust modules passed.
- A Node VM check ran the fixed action script against a stand-in form:
  same-document fill/submit worked; document changes, a detached target and
  cross-origin submission did not submit.
- Not verified here: native WebView behavior or the real-app visual gate.
  Check the four-tab refusal and approval controls for focus, text contrast,
  spacing and wrapping in light and dark at wide and narrow widths.

## Source only: Space thread deletion (2026-11-30, threaddelete lane, local)

Not a release result. The threaddelete lane ran these on the server
source, with `CARGO_TARGET_DIR` on the lane's own target and
`CARGO_BUILD_JOBS=4`:

- `cargo test -p metro-server --lib`: 492 passed, 1 ignored. They include
  four focused `thread_deletion::` unit tests: nothing reaches a deleted
  thread and tags of it are refused; only exact links to the thread
  outside code are unlinked (code keeps them); agents' links to it become
  labels, both in stored replies and in replies or results appended
  after deletion; and removing a tag keeps the message's other tags.
- `cargo test -p metro-server --test thread_deletion`: 4 passed (only the
  owner deletes, never a top-level room; everything in the thread goes; a
  tombstoned anchor goes with its thread; a running run stops and writes
  nothing after).
- Integration suites, all passed: `api` 24, `archive` 3, `attachments` 10,
  `chat_threads` 5, `compaction` 9, `device_relay` 7,
  `message_lifecycle` 28, `message_time` 5, `meta_agent` 18,
  `notifications` 5, `pages` 30, `providers` 17, `refs` 2, `replies` 11,
  `schedules` 2, `shell` 9, `steering` 14 and `web_search` 21.
- `--test model_routing`: 23 passed, 1 failed
  (`space_agents_are_owner_managed_and_member_readable`). The test still
  expects 11 default tools, but HEAD already has 12. This lane doesn't
  change it, and the failure was reproduced independently.
- `cargo clippy -p metro-server --all-targets -- -D warnings` and
  `cargo fmt --all --check` passed.

Desktop and web app, in `apps/desktop` with the pinned NSH 0.6.1:

- `nsh check` passed (final run).
- `nsh test` on each file, all passed:
  `src/features/space/DeleteThread.test.tsx` 4,
  `src/features/replies/Replies.test.tsx` 13 (4 new) and
  `src/features/Conversation.test.tsx` 22. Unchanged neighbouring files
  also passed: `src/features/Archive.test.tsx` 5,
  `src/features/Shell.test.tsx` 24,
  `src/features/chatThreads/ChatThreads.test.tsx` 6 and
  `Navigation.test.tsx` 2.

The desktop tests ran headless on the Linux and iOS profiles against the
test fake server. Not run: a native GUI, a real browser, or the desktop
app against a real server.

## Source only: Archive (2026-11-30, archive lane, local)

Not a release result. The archive lane ran these on the server, API,
desktop and web app sources. Server, with `CARGO_TARGET_DIR` on the
lane's own target and `CARGO_BUILD_JOBS=4`:

- `cargo test -p metro-server --lib archive::`: 4 passed (access checks,
  unarchive on a new `message` or `agent` event in the same write, purges
  on leaving and deleting, and a 0.7.0 database upgrade that keeps its
  data and reopens cleanly).
- `cargo test -p metro-server --test archive`: 3 passed (the HTTP
  contract, `archived` in the Space, room, Chat thread and Page lists,
  `404` for outsiders and unknown ids on archive and unarchive, Chat
  thread message, leave, Page soft delete and Space delete).
- Touched modules' tests: `--test api` 24 passed and `--test replies` 11
  passed (three list assertions updated for `archived`),
  `--test chat_threads` 5 and `--test pages` 30 passed, and
  `--lib -- db:: chat_threads:: pages:: spaces::` 97 passed, 1 ignored.
- `cargo fmt --all --check` and
  `cargo clippy -p metro-server --all-targets -- -D warnings` passed.

Desktop and web app, with the pinned NSH 0.6.1:

- `nsh check` passed.
- `nsh test` on each file, all passed:
  `src/features/Archive.test.tsx` 5 (hover, keyboard and the Chat thread
  Delete confirmation on headless Linux; the touch menu on headless iOS;
  Space threads, **Open** and **Unarchive**; Pages in the web app; a new
  message bringing a Chat thread back), `Navigation.test.tsx` 2,
  `src/features/Shell.test.tsx` 24,
  `src/features/chatThreads/ChatThreads.test.tsx` 6,
  `src/features/replies/Replies.test.tsx` 9,
  `src/features/pages/Pages.test.tsx` 50, `WebApp.test.tsx` 7 and
  `src/ui/theme.test.tsx` 49.
- `python3 -B -m unittest discover -s packaging -p test_package.py`: 14
  passed.
- `nsh package App.tsx --target web --icon assets/metro-256.png` into a
  scratch folder, then `python3 -B packaging/package.py web-notices` on
  it, passed; the staged Lucide notice names the Archive and Archive
  Restore glyphs.

Not run: a native GUI or a real browser.

## Source only: Windows test profiles (2026-11-30, local)

`actionlint` 1.7.12 passed, and `python3 -B -m unittest discover -s packaging`
ran 299 tests with 23 skips. This checks the workflow contract locally:
`windows-tests` uses debug on non-release runs and keeps uncached release-mode
tests for official releases. A GitHub PR run is still needed to verify the
native Windows tests and measure the timing.

## Source only: desktop microphone (2026-11-30, voice-native lane, local)

In the source, not released at the time. The voice-native lane (`lane/071-voice-native`)
ran, on Linux x64 with ALSA headers:

- `cargo test -p metro-connector --lib desktop::` (37, including 5 new in
  `desktop::mic`: 48 kHz stereo to 16 kHz mono WAV, the 10-minute cut,
  refused, missing, silent and failed microphones, and the bridge routes over
  loopback HTTP with a stand-in capture), `--test desktop_bridge` (7),
  `--test desktop_web_search` (7) and `cargo test -p metro-desktop` (17 and 8;
  the real-microphone test is `#[ignore]`d): all passed. Run by hand, that
  test reported `mic_no_device` on this headless machine.
- `cargo clippy -p metro-desktop -p metro-connector --all-targets -D
  warnings` and `cargo fmt --check`: clean. `cargo check --target
  x86_64-pc-windows-gnu -p metro-desktop --all-targets` in
  `metro-package-builder:windows-gnu`: clean.
- `packaging/cargo-notices.py` for `metro-desktop`, `metro-server` and
  `metro-tui` on Linux, Windows (MSVC) and macOS (arm64) targets: generation
  ran, but the macOS objc2 entries then carried only the upstream licensing
  overview, not the MIT grant and copyright notices.
- `python3 -m unittest` of `packaging/test_release_workflow.py` (35),
  `test_package.py` (15) and `test_ci_runner_routing.py` (10): passed.
- `nsh check`, and `nsh test` on `Voice.test.tsx` (7), `device/bridge.test.ts`
  (3) and `ModelConnections.test.tsx` (18): passed.

**Not demonstrated:** recording from a real microphone on any platform, the
macOS permission prompt, Windows privacy settings, and a packaged build.

## Source only: voice (2026-11-30, voice lane, local)

In the source, not released at the time. The voice lane (`lane/071-voice`) ran, on
Linux x64:

- `cargo test -p metro-model-protocol`: 19 unit tests (4 new audio checks:
  audio types, WAV length, transcription and speech bounds) and its
  integration tests, all passed.
- `cargo test -p metro-server --lib providers::`: 36 passed, including the
  new 0.7.0 upgrade test (`a_070_database_gains_the_voice_capabilities_and_keeps_its_rows`).
- `cargo test -p metro-server --test voice --test providers --test
  provider_sharing --test web_app --test connection_models --test
  media_embeddings --test search`: 2, 17, 21, 3, 4, 8 and 4 passed.
  `tests/voice.rs` runs against a loopback fake of OpenAI's audio API.
- `cargo clippy -p metro-model-protocol -p metro-server --all-targets -- -D
  warnings` and `cargo fmt --all -- --check`: clean.
- `nsh check` (NSH 0.6.1): clean. `nsh test` on
  `src/features/voice/Voice.test.tsx` (5, new), `providerGroups.test.ts`
  (13), `ModelConnections.test.tsx` (18), `SettingsNavigation.test.tsx`
  (5), `Conversation.test.tsx` (22), `dms/Messaging.test.tsx` (8),
  `ui/theme.test.tsx` (49), `Shell.test.tsx` (24) and `WebApp.test.tsx`
  (7): all passed.

**Not demonstrated:** recording in a real browser (the desktop tests use a
stand-in recorder), playback on any desktop platform or browser, and any
real OpenAI or self-hosted Whisper or speech endpoint.

### M1 voice review fixes (source only, local)

- NSH 0.6.1 `nsh check` and `nsh test src/features/voice/Voice.test.tsx`
  (13 passed): pre-record disclosure, cancellation and auto-upload at the
  time limit; fake browser recorder failures and per-track release; exact
  scratch-file cleanup with a fake filesystem; scoped automatic speech,
  late replies, access loss, Settings, opt-out and inactivity.
- Launcher `cargo check --offline --locked -p metro-desktop --bin
  metro-desktop` passed with the local ALSA development files.
- Nine targeted packaging, installer and workflow tests passed. Tested
  exact renderer sound bytes and launcher-only ALSA policy with fixtures.
  Runtime package file lists include `libasound.so.2` on
  [Debian 13](https://packages.debian.org/trixie/amd64/libasound2t64/filelist),
  [Ubuntu 24.04](https://packages.ubuntu.com/noble/amd64/libasound2t64/filelist),
  [Arch](https://archlinux.org/packages/extra/x86_64/alsa-lib/files/) and
  [Fedora](https://packages.fedoraproject.org/pkgs/alsa-lib/alsa-lib/fedora-43.html).
- Ran offline Cargo notice generation for arm64 macOS against the locked
  desktop, server and terminal-client dependencies, then ran the package
  content check on the generated file. The objc2 sections carry the
  original overviews, the [upstream MIT notice](https://github.com/madsmtm/objc2/blob/ee9a7ada2131f5944b8750428e265c15632f2a19/LICENSE-MIT.txt)
  and the [predecessor's attribution](https://github.com/SSheldon/rust-objc/blob/c8696b0cd1932fdf1b5b22c03af86f32a934f42f/LICENSE.txt).
  This checked the notice content, not a signed macOS archive.

**For the integrated gate:** check the real Linux artifact, and check the
dictation notice and recording controls in light and dark at wide and
narrow widths for keyboard focus, contrast, spacing and wrapping. No real
microphone or playback was tested in this review.

### M1 voice re-review fixes (source only, local)

- `cargo test --locked -p metro-server --test voice`: 3 passed. Two
  clients and a held loopback provider response verified that opt-out
  blocks new automatic provider calls and withholds stale audio even after
  re-enabling. Manual speech still works with automatic reading off.
- NSH 0.6.1 `nsh check` and `nsh test src/features/voice/Voice.test.tsx`:
  19 passed in the final run. Headless coverage includes delayed playback
  after another client opts out, leaving the Settings microphone test at
  each stage, picker isolation on sign-out, and no capture on older
  servers. The tests use stand-ins for the browser recorder and launcher.
- The real-app visual gate, real microphone permission/capture and audio
  playback were not exercised in this lane.
- Windows signing fixture follow-up: `python3 -m unittest discover -s
  packaging/windows-signing -p 'test_*.py'` passed (35 passed, 6 skipped).
  The branded inventory fixture uses the checkout's notification sound;
  production inventory validation is unchanged.

## Published: Metro 0.7.0 (2026-11-29, GitHub release v0.7.0)

**What was published.** The stable
[Metro 0.7.0 release](https://github.com/wnzn/metro/releases/tag/v0.7.0)
was published at `2026-11-29T22:10:14Z` (not a draft or prerelease,
marked latest). Tag `v0.7.0` points to
`e048916c211038fd466ea1f96028061c4db1abf4`, the merge of
[PR #30](https://github.com/wnzn/metro/pull/30) (merged
`2026-11-29T21:36:42Z`, head `ed1162d`). The publishing run was the push
to `main`,
[CI 46313114047](https://github.com/wnzn/metro/actions/runs/46313114047)
(created `2026-11-29T21:36:45Z`, finished `22:10:19Z`, about 33.5
minutes; 0.6.5's took about 57), which succeeded on its first attempt.
Windows code signing (`publish / windows-sign`) was skipped.

The [0.7.0 guide](released-0.7.0.md) describes the shipped changes.

**Release runners.** Official Linux and macOS builds ran on the
self-hosted runners, Windows and the images on GitHub's machines. All the
jobs listed here succeeded:

| Runner | Jobs |
| --- | --- |
| `metro-ci-linux-docker-services-2` | `rust`, `containers`, `release / runner-linux`, `release / desktop-linux` |
| `metro-ci-macos-arm64` | `release / desktop-macos` |
| GitHub-hosted | `workflows`, `release-policy`, `desktop`, `packaging`, `containers-arm64`, `release / meta`, `release / ui`, `release / windows-tests`, `release / desktop-windows`, `release / windows-distribution / seed`, `release / windows-distribution / preview`, `publish / authorize`, `publish / tag`, `publish / assets`, `publish / images / guard`, both `publish / images / build` jobs (`linux/amd64` on `ubuntu-24.04`, `linux/arm64` on `ubuntu-24.04-arm`), `publish / images / media`, `publish / images / media-reference`, `publish / images / publish`, `publish / images / sign`, `publish / sign / authorize`, `publish / sign / sign`, `publish / publish` |

Skipped, as designed for this push: `package-smoke`,
`release / windows-update-builds` and
`release / windows-distribution / updates` (no `windows_updates` change),
`release / assets` and `publish / windows-sign`. The release builds
started beside the CI jobs, and `publish / authorize` started only after
both had finished. The `containers` job reported Landlock ABI 8.
`release / windows-distribution / preview` (GitHub image
`windows-2025-vs2026`) installed the unsigned MSI into a chosen folder,
matched it to the release, ran the server, uninstalled it, and passed the
MSI lane's native upgrade, repair, refused-downgrade and uninstall tests,
unattended. The Mac
job installed the archive and passed its headless check; the runner had
no Aqua session (`launchctl managername: System`), so it did not open an
app window.

**Final PR CI.** [Run 46311457198](https://github.com/wnzn/metro/actions/runs/46311457198)
at `ed1162d`, the head of PR #30. Attempt 1 (`21:19:03Z` to `21:32:16Z`,
about 13 minutes) passed every job but `package-smoke / desktop-macos`,
which failed after 23 seconds with exit code 127 because `rustup` was
missing from the Mac CI host's job `PATH`. After `rustup` was restored on
that host, attempt 2 reran only that job and `package-smoke / assets`;
both passed (`21:35:37Z`). This was the first recorded run of
`containers-arm64` (passed in 4m45s on GitHub's arm64 runner), and the
PR ran `windows-update-builds` and `windows-distribution / updates`
(both passed). `release-policy`, `release` and `publish` were skipped.

**Assets** (22):

| File | Verification |
| --- | --- |
| `Metro-0.7.0-linux-x64.tar.gz` + `.sha256` | `Metro-0.7.0-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.7.0-macos-arm64.tar.gz` + `.sha256` | `Metro-0.7.0-macos-arm64.tar.gz.sigstore.json`; app ad hoc signed, not notarized |
| `Metro-0.7.0-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.7.0-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.7.0-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.7.0-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-macos.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.7.0/IMAGES.txt)
records these references:

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.7.0` | `sha256:eac2a17d68c2fec80cd2bc6e953e140860da2bc203cdc31470e396f66ad94063` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:3abe8ed289b97f3f1bed79d7b8f3749eed01a15df1f0166688d832eb5ef36a0c` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:3cef254f158ffe0946cfb6bf3759164f09f6909aac734d80069d3ff07b58df7a` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.7.0` | `sha256:371ff5c3e19b5961169e7ff2f6d16174487088b7d1a1c34943c533d2e5a76445` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:06b8340751d4d677d5c03b39d1627a720904c0f8ea4e3556fad1da335d4d94f3` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:f30890ffd2bb9d24683e9139997d9f5a046c017cf42c5e81cc19dc1e44240b95` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.0` | `sha256:afeb69634ce1d5dcc6c9577a8932a805f65272688b8877ba9b22455f1803a6bf` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:76fb350086fd590df22d57ebc13cd27527e85bee194030d03e2ad2daa0f8f479` | `linux/amd64` |

**How it was checked** (2026-11-30, read-only; every release file was
downloaded into a new empty folder and treated as untrusted data):

```sh
gh release view v0.7.0 --repo wnzn/metro --json tagName,publishedAt,isPrerelease,isDraft,url,targetCommitish,assets
gh api repos/wnzn/metro/releases/latest --jq .tag_name           # v0.7.0
gh api repos/wnzn/metro/git/ref/tags/v0.7.0                      # e048916c…
gh pr view 30 --repo wnzn/metro --json mergeCommit,url,mergedAt,headRefOid
gh api repos/wnzn/metro/actions/runs/46313114047
gh api repos/wnzn/metro/actions/runs/46313114047/jobs --paginate
gh api repos/wnzn/metro/actions/runs/46311457198/attempts/1/jobs --paginate
gh api repos/wnzn/metro/actions/runs/46311457198/attempts/2/jobs --paginate
gh api repos/wnzn/metro/actions/jobs/<id>/logs                   # Landlock ABI, Mac headless check, PR attempt 1 failure
gh pr checks 30 --repo wnzn/metro
gh release download v0.7.0 --repo wnzn/metro -D <new empty dir>  # all 22 files
sha256sum -c SHA256SUMS                                          # all 17 entries OK
sha256sum -c <each>.sha256                                       # all 5 OK
sh packaging/release-signatures/install_cosign.sh <tools dir>/cosign   # cosign v3.1.4, pinned checksum OK
python3 -I packaging/release-signatures/release_signatures.py verify --version 0.7.0 \
  --revision e048916c211038fd466ea1f96028061c4db1abf4 --cosign <cosign> --directory <dir>
docker buildx imagetools inspect ghcr.io/wnzn/<image>:v0.7.0     # server, runner, embeddinggemma2
cosign verify <the release-images.yml flags> <repo>@<digest>     # each of the 8 digests
```

Results:

- The release lists exactly the 22 asset names above; `SHA256SUMS` lists
  the 17 files that aren't signatures or itself, and every file matched.
- **File signatures, verified independently:** the release's own
  verifier (the same check `release-publish.yml` runs before publishing)
  passed with `cosign verify-blob` against public Sigstore trust roots for
  `SHA256SUMS` and the three `.tar.gz` archives, each bound to
  `sign-release-assets.yml@refs/heads/main`, issuer
  `https://token.actions.githubusercontent.com`, the Fulcio claims for
  repository `wnzn/metro`, commit `e048916`, ref `refs/heads/main`, the
  calling workflow `ci.yml` and a `push` trigger, and each archive's own `RELEASE.json` saying `0.7.0`.
- **Images:** each tag resolves to the index digest in `IMAGES.txt`, with
  the same per-platform digests (server and runner `linux/amd64` and
  `linux/arm64`, the media image `linux/amd64`). `ghcr.io/wnzn/metro-server:latest`
  doesn't exist.
- **Image signatures, verified independently:** `cosign verify` passed
  for all eight digests with identity
  `https://github.com/wnzn/metro/.github/workflows/release-images.yml@refs/heads/main`,
  the same issuer, workflow repository `wnzn/metro`, ref `refs/heads/main`,
  sha `e048916…`, trigger `push`, and the signed annotations
  `org.opencontainers.image.revision`, `.version=v0.7.0`, `.source` and
  `dev.metro.source-ref`; one signature each.

No release binary or container was run in this check, and the Windows
files were not inspected for Authenticode (the signing job was skipped,
and the files are documented as unsigned). The native Windows and macOS
CI runs were unattended. Real vendor accounts and sign-ins remain
unverified.

**Release record check** (2026-11-30, local, `TMPDIR` off `/tmp`):
`python3 -B -m unittest discover -s packaging`: 298 tests, OK (23
skipped). `METRO_TEST_COSIGN=<cosign v3.1.4> python3 -B -m unittest
discover -s packaging/release-signatures`: 18 tests, OK (none skipped).

## Source only: arm64 image gate and capture script token checks (2026-11-30, prerelease lane, local)

`lane/070-prerelease` (in the source, not released at the time; later
released in 0.7.0):

- **New CI job `containers-arm64`** (`ci.yml`). On GitHub's hosted
  `ubuntu-24.04-arm` runner, never self-hosted and with no secrets, it:
  - builds `--target server` and `--target runner` natively from the
    Dockerfile;
  - checks that the server image has `web/index.html` and
    `web/licenses/NOTICES.txt`, and that the copy in
    `/usr/share/metro/licenses` is identical;
  - runs the release's own image smoke (`packaging/image_smoke.py`) for
    `linux/arm64`.

  It runs on the `containers` segment, which `image_smoke*.py` now also
  triggers, so a version bump always runs it. `publish` needs it to
  succeed. **It hadn't run yet at this cut.** No arm64 machine was
  available locally. Its first runs, on PR #30 and in the 0.7.0 release
  run, passed; see the
  [release record](#published-metro-070-2026-11-29-github-release-v070).
- **Image smoke.** The smoke now also loads `/` (`text/html`) and
  `/licenses/NOTICES.txt` (`text/plain`, the notices header) with no
  credentials. This applies to release-images.yml on both architectures
  too. Run locally on amd64 with the server image built from this source
  and a runner image from `0a3ade0` (same Dockerfile and crates): PASS.
- **Capture scripts.**
  - `capture-routing.sh` and `capture-library.sh` now pass NSH's output
    through `redact.py`: every token in the secrets folder and every
    fixture `key`.
  - `capture-web.sh` makes the dev token itself, in a mode-600 file
    (`web-shots.mjs --token-file`). Afterwards it checks the output, the
    run's log, the checkout and the review folder for it.
  - `capture-fixtures.sh` passes the fake bridge token in a mode-600
    `--env-file` instead of in argv. Afterwards it checks the output and
    NSH's log for it.
  - All four were run into scratch folders; `docs/screenshots/` is
    unchanged. They used the release `metro-server` and web build copied
    from the amd64 server image above, and NSH 0.6.1. All passed, and no
    token check fired.
- **Desktop.** When an agent's colour is missing, the fallback is now Cyan,
  matching the server's first agent (`api/spaces.ts`, `api/client.ts`).
  `nsh check` and the four affected test files pass.

## Source only: screenshots of the 0.7.0 source (2026-11-30, finish lane, local)

`lane/070-finish` (in the source, not released at the time; version 0.7.0
in the manifests, later released in 0.7.0). Every file in `docs/screenshots/` (39) was
retaken from this source with the scripts in `apps/desktop/dev/screenshots/`,
which are in git; `local-workspace-relaunch.png`, the 0.2.0 candidate's QA
shot, was removed and `local-workspace.png` added. Desktop shots ran
natively on NSH 0.6.1's Linux (GTK 4) host under Xvfb in
`metro-desktop-shots:trixie` (`:trixie-media` for the library), against
debug `metro-server` and `metro-runner` 0.7.0 on loopback. Every model was
a local double (`scripted_model.py`, and the loopback fixtures for System
One, embeddings and media embeddings); no real vendor was called.

| Script | Files | Result |
| --- | --- | --- |
| `capture.sh` (dark and light) | `connection`, `connection-error`, `room-runner`, `inspector-context`, `inspector-more-tabs`, `inspector-strip`, `inspector-tools`, `inspector-files`, `inspector-usage`, `inspector-runs`, `thread`, `agent-thinking`, `agent-activity-expanded`, `chat-runs`, `space-members`, `settings-space-runner`, `icon-picker`, `settings-runners`, `settings-providers`, `settings-profile`, `settings-appearance`, `settings-device-onboarding` | pass; the Space runner loaded its MCP server and two skills |
| `capture-fixtures.sh` | `runner-mcp-skills`, `local-workspace` | pass; against the test fake server and a fake launcher bridge, not a live runner or local server |
| `capture-web.sh` | `web-app`, `web-app-phone`, `admin-prompts` | pass; no console error in the browser |
| `capture-routing.sh` | `model-routing`, `model-routing-dataflow`, `model-sharing`, `route-attribution` | pass; the routed turn went through the System One fixture to Bob's shared endpoint |
| `capture-library.sh` | the six `library-*` files | pass; Bob's removal closed his viewer |
| `capture-discovery.sh` | `semantic-search`, `scheduled-tasks` | pass; System One was called, and the one-time task dispatched |

Four scripts end with their own token check: `capture.sh`,
`capture-routing.sh`, `capture-library.sh` and `capture-discovery.sh`. Each
found none of its tokens or keys in the output, the checkout or the staged
app. At this point `capture-web.sh` had no such check (its dev token was
random and removed with its temp folder), and `capture-fixtures.sh` used
the published test value from the fake bridge; both checks were added
afterwards ([below](#source-only-arm64-image-gate-and-capture-script-token-checks-2026-11-30-prerelease-lane-local)).
Only `capture.sh` and `capture-discovery.sh` redacted NSH's output in this
run. Every shot was reviewed by eye: no token on screen
(the device token is masked; sign-in shots aren't used). They were written
with ImageMagick at PNG compression level 9, lossless.

Script changes: the scripts pass the launcher's proxy route to the app
(without it, the redesigned connect flow asks the plain-HTTP question for
loopback); the library script keeps the manifest's own capabilities; the
routing and main captures run one short scenario each (NSH ends a steps
run at 30 s); the main capture replaces the 0.6 scenarios; and
`capture-profile.sh` with its templates was removed, superseded by
`capture.sh`.

## Source only: faster CI and release (2026-11-29, CI lane, local)

`lane/070-ci` at `cadbcd9` (in the source, not released at the time; later
released in 0.7.0;
[deploy.md](deploy.md#ci-and-publishing)):

- Only `rust`, `containers`, `runner-linux`, `desktop-linux` and the Mac
  build use the self-hosted runners. `desktop` (3 NSH workers), `packaging`
  and `release.yml`'s `meta`, `ui` and `assets` run on GitHub's machines.
- `windows-tests` runs the native Windows tests beside the package build,
  which now only builds, packages and smokes. Official release runs restore
  no cache there either (`lane/070-m2fix`).
- `windows-update-builds` moved into `release.yml` and runs only with the
  new `windows_updates` segment. Markdown under `packaging/` and `.github/`
  runs no jobs.
- `release` needs only `workflows` and `release-policy`. `publish` needs
  `release` and every gate to succeed.
- `release-images.yml`'s media image builds beside the core images, and a
  separate `media-reference` job checks it with the release server binary.
- `self-hosted-ci.yml` is removed.

**Not yet shown at this cut:** any GitHub run of these workflows. That includes the
new job graph and its timings, the hosted `desktop` with 3 workers, the
first `windows-tests` cache (cold until a `main` push saves it), a PR that
skips the update tests, the overlapped release, and `media-reference`
(release runs only). The main-branch protection requires only `rust`,
`containers` and `workflows` (read with `gh api`), and those names are
unchanged. The new job graph, the hosted `desktop`, the overlapped
release and `media-reference` later ran in the
[0.7.0 release run](#published-metro-070-2026-11-29-github-release-v070);
the `windows-tests` cache and a PR that skips the update tests are still
not shown.

Checked locally, with `TMPDIR` off `/tmp`:

```sh
~/.cache/actionlint-1.7.12/actionlint -color                    # clean
shellcheck -s sh packaging/*.sh                                 # clean
python3 -B -m unittest discover -s packaging                    # 295 tests, OK (23 skipped: no pwsh or MSI tools)
python3 -B -m unittest discover -s packaging/release-signatures # 18 tests, OK (1 skipped)
python3 -B -m unittest discover -s packaging/windows-signing    # 41 tests, OK (6 skipped)
python3 -B -m unittest discover -s ops/github-runner            # 34 tests, OK
```

## Published: Metro 0.6.5 (2026-11-28, GitHub release v0.6.5)

**What was published.** The stable
[Metro 0.6.5 release](https://github.com/wnzn/metro/releases/tag/v0.6.5)
was published at `2026-11-28T19:30:27Z` (not a draft or prerelease,
marked latest). Tag `v0.6.5` points to
`01004650ece82f4759a9ed504a12837dc2aea3c1`, the merge of
[PR #27](https://github.com/wnzn/metro/pull/27).
The publishing run was the push to `main`,
[CI 46176489522](https://github.com/wnzn/metro/actions/runs/46176489522)
(created `2026-11-28T18:33:17Z`), which succeeded. Windows code signing
was skipped.

**Release runners.** This was the first release built on the new
self-hosted runners. All the jobs listed here succeeded:

| Runner | Jobs |
| --- | --- |
| `metro-ci-linux-docker-services-2` | `desktop`, `packaging`, `containers`, `rust`, `release / meta`, `release / ui`, `release / runner-linux`, `release / desktop-linux` |
| `metro-ci-macos-arm64` | `release / desktop-macos` |
| GitHub-hosted | `workflows`, `release-policy`, `release / desktop-windows`, `release / windows-distribution / seed`, `release / windows-distribution / preview`, `publish / authorize`, `publish / tag`, `publish / assets`, `publish / images / guard`, both `publish / images / build` jobs (amd64 and arm64), `publish / images / media`, `publish / images / publish`, `publish / images / sign`, `publish / sign / authorize`, `publish / sign / sign`, `publish / publish` |

The `containers` job reported Landlock ABI 8. The Mac job installed the
archive and passed its headless check; the runner had no Aqua session,
so it did not open an app window.

**Final PR CI.** [Run 46172468310](https://github.com/wnzn/metro/actions/runs/46172468310)
(created `2026-11-28T17:48:49Z`) at `13d4e12`, the head of
[PR #27](https://github.com/wnzn/metro/pull/27), succeeded. Its Linux
jobs ran on `metro-ci-linux-docker-services-2`, `package-smoke /
desktop-macos` on `metro-ci-macos-arm64`, and `windows-update-builds`,
`package-smoke / desktop-windows` and the three `package-smoke /
windows-distribution` jobs (including `updates`) on GitHub-hosted
`windows-2025`. `release-policy`, `release` and `publish` were skipped.

The [0.6.5 guide](released-0.6.5.md) describes the shipped changes.

**Assets** (22):

| File | Verification |
| --- | --- |
| `Metro-0.6.5-linux-x64.tar.gz` + `.sha256` | `Metro-0.6.5-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.6.5-macos-arm64.tar.gz` + `.sha256` | `Metro-0.6.5-macos-arm64.tar.gz.sigstore.json`; app ad hoc signed, not notarized |
| `Metro-0.6.5-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.6.5-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.6.5-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.6.5-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-macos.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.6.5/IMAGES.txt)
records these references and the workflow's keyless Sigstore verification
of each digest against the exact source commit.

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.6.5` | `sha256:23834dac20adf044ee22886077718d8294d7ec0f3aeb47998b11799ea9f948c4` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:2d224fec2cfe610333c95c614cb712575a32cae12759752d9bafc3d5bcbcb1aa` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:2ca270ffbb94282866716e7c38dca8b3cabd94c8506b150e25570f4159cb2cb1` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.6.5` | `sha256:11debf1b2fe67389f827248be7892189d3ad3936acdaa94929f36c4ea730e391` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:77df2a725504c9b1e639784ab2488313f740e891d476588f23151fe86ddfb074` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:fc2621a87e9c614f98f78c52194199fb81a41168af556e190405a17f471404f3` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.6.5` | `sha256:754ed1d58ee0b996360ea14ba77f0a54b99a6a80e1013bfe0e10481ed36d004e` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:1b6257195251bcd75c996a805e36735e2e44bfcf329206a1eaf14a1cd39d9593` | `linux/amd64` |

**How it was checked** (2026-11-29, read-only):

```sh
gh release view v0.6.5 --repo wnzn/metro --json tagName,publishedAt,isPrerelease,isDraft,url,assets
gh api repos/wnzn/metro/releases/latest --jq .tag_name
gh api repos/wnzn/metro/git/ref/tags/v0.6.5
gh pr view 27 --repo wnzn/metro --json mergeCommit,url
gh api repos/wnzn/metro/actions/runs/46176489522
gh api repos/wnzn/metro/actions/runs/46176489522/jobs --paginate
gh api repos/wnzn/metro/actions/jobs/141081015025/logs
gh run view 46176489522 --repo wnzn/metro --job 141076319559 --log
gh pr checks 27 --repo wnzn/metro
gh api repos/wnzn/metro/actions/runs/46172468310
gh release download v0.6.5 --repo wnzn/metro -p IMAGES.txt -p SHA256SUMS -D <new empty dir>
```

The release lists all 22 asset names and `IMAGES.txt` matched its
checksum in `SHA256SUMS`. No release binary or container was run and no
signature was independently verified in this check. The native Windows
and macOS CI runs were unattended. Real vendor accounts and sign-ins
remain unverified.

**Release record check** (2026-11-29, local):
`python3 -m unittest discover -s packaging`: 298 tests, 275 passed and
23 skipped.

## Pre-release gate: Metro 0.6.5 (2026-11-28, GitHub CI and local)

These checks preceded publication and did not use release files. See
[what changed](released-0.6.5.md). `release/065` at `43023f7` (version
0.6.5). Neither CI run below contains the self-hosted CI lane
(`lane/065-ci`: self-hosted runner selection, the macOS arm64 archive,
bookworm-built Linux binaries) or the port fixes (`ac7a975`, `43f3d01`);
no CI run of `release/065` was recorded at this point. The later
[final PR CI and release runs](#published-metro-065-2026-11-28-github-release-v065)
are recorded with the release.

- **Native Windows CI:** all required checks passed on
  [PR #26](https://github.com/wnzn/metro/pull/26) at `cd78e6d` in
  [run 46134350031](https://github.com/wnzn/metro/actions/runs/46134350031),
  on GitHub-hosted `windows-2025`. All seven script-install update
  end-to-end scenarios passed (`windows_update_e2e.py`: a 0.4.0 script
  install migrated, the installer lock, 1.0.0 → 1.0.1, stale-start
  forwarding, rollback from a broken 1.0.2, Status and Uninstall). The MSI
  update harness passed 79 checks with 0 failures: `update`,
  `failure-retry`, `helper-killed` and `helper-msiexec-killed` for the
  current user; `update` and `failure-retry` for a standard user. Native
  unit tests also passed, including the update-state and MSI-journal
  sharing tests and the POSIX-semantics replace (`win_rename`).
- **Main push:** [run 46148980109](https://github.com/wnzn/metro/actions/runs/46148980109)
  (merge `72f59be`) failed in the Rust job only:
  `ask_agent_runs_the_rig_tool_loop_through_the_space_runner`. Another
  test released an ephemeral port to simulate an offline model; the
  tool-loop test's mock model got that port and recorded the offline
  test's request first. That request had no workspace tools, so the
  tool-loop assertion failed. `ac7a975` fixes the two server tests (in
  `api.rs` and `updates.rs`) by holding bound sockets that never listen,
  for the whole test; `43f3d01` does the same for the release-fetcher and
  runner HTTP fixtures.
- **Self-hosted CI:** `metro-ci-linux-docker` and `metro-ci-macos-arm64`
  are registered and online. Neither run above contains the workflows
  that select them, so no job on either is recorded. (The `desktop` job in
  both runs used the older `metro-ci-linux-x64` runner.)
- **Local Linux, at `43023f7`:** `cargo fmt --all --check` and
  `cargo clippy --locked --workspace --all-targets -- -D warnings`
  passed. `cargo test --locked --workspace` with
  `METRO_SERVER_BIN=$CARGO_TARGET_DIR/debug/metro-server`: 1,382 passed,
  0 failed, 3 ignored (`metro-server` alone: 809 passed, 1 ignored).
  `python3 -m unittest discover -s packaging`: 298 run, 275 passed,
  23 skipped. Stress loops: `metro-server` `--test api --test updates`
  100 times with 0 failures; `metro-release --test fetch` with
  `metro-runner --test runner_http` 30 times with 0 failures.
- Review: Opus 5.5. It corrected this entry: it now names the commits
  each CI run tested, and it replaces stress-loop counts that weren't
  recorded with its own reruns. It found no code issues in `43f3d01` or
  the version bump. No second review has been recorded.

**Not verified:** native Windows by a person, an update from a real
Sigstore-signed release, the MSI kill scenarios' stay-on-old and
stop-safely recovery paths in native end-to-end runs (covered by unit
tests only), any CI run of the macOS arm64 archive or on either
self-hosted runner, or a macOS app launch on the Mac runner. (The
release record above covers the later self-hosted and macOS runs.)

## Source only: self-hosted CI runners and an ad hoc Apple-silicon build (2026-11-28, CI lane, local)

`lane/065-ci` at `9aef369`, merged with `feat/windows-updates` at `af0dac6`
(in the source, not released at the time; later released in 0.6.5;
[deploy.md](deploy.md#which-machines-run-ci),
[install.md](install.md#desktop-on-macos)):

- trusted runs put every Linux job on `metro-ci-linux-docker` and
  `desktop-macos` on `metro-ci-macos-arm64`; forks and anything uncertain
  stay on GitHub's machines; tagging, images, signing and publication stay
  GitHub-hosted;
- `desktop-macos` is restored for Apple silicon only, ad hoc signed, and its
  archive is part of every preview and release, with a Sigstore bundle.

**Not yet shown at this cut:** any GitHub run of these workflows, either
self-hosted runner taking a job, the macOS build or launch smoke on the
Mac runner, the rootless-Docker `containers` job, or a release with the
macOS archive. See the later [release record](#published-metro-065-2026-11-28-github-release-v065).

Checked locally, with `TMPDIR` off `/tmp`:

```sh
~/.cache/actionlint-1.7.12/actionlint -color -shellcheck <docker shellcheck wrapper>  # clean
# ci.yml's "Every action is pinned" grep                                    # no unpinned actions
python -B -m unittest discover -s packaging                  # 294 tests, OK (8 skipped), pwsh 7.7.0 on PATH
python -B -m unittest discover -s packaging/release-signatures  # 18 tests, OK (1 skipped)
python -B -m unittest discover -s packaging/windows-signing     # 41 tests, OK
python -B -m unittest discover -s ops/github-runner             # 34 tests, OK
```

The pinned PowerShell `powershell-7.7.0-linux-x64.tar.gz` matched GitHub's
asset digest `c89d9c68…` and ran (`7.7.0`) on Debian 13.

Follow-up on the same branch (Linux build container, macOS headless check):

- `desktop-linux`'s build step, run by hand on Debian 13 with rootful Docker
  (the `--user` path, not the rootless one): `cargo build --release` of
  `metro-desktop`, `metro-server` and `metro-tui` in `Dockerfile.build`'s
  `linux` stage, offline, finished in 114 s. The binaries belong to the
  invoking user, and `package.py`'s check reports glibc 2.34 for all three.
- `smoke-macos-headless.sh`: shellcheck clean, and its preflight failures
  were checked on Linux. It hasn't run on a Mac.
- Rerun: packaging 298 tests OK (8 skipped), release-signatures 18 OK
  (1 skipped), windows-signing 41 OK, ops/github-runner 34 OK, actionlint
  clean.

## Published: Metro 0.6.4 (2026-11-28, GitHub release v0.6.4)

**What was published.** The stable
[Metro 0.6.4 release](https://github.com/wnzn/metro/releases/tag/v0.6.4)
was published at `2026-11-28T01:51:42Z` (not a draft or prerelease,
marked latest). Tag `v0.6.4` points to
`ddbfe421c623292b556f88f2ec7855fd0a9862b5`, the merge of
[PR #24](https://github.com/wnzn/metro/pull/24).
The only Actions run on that commit is the push to `main`,
[CI 46090688619](https://github.com/wnzn/metro/actions/runs/46090688619)
(created `2026-11-28T00:58:10Z`), which succeeded, including the
release Windows desktop and preview jobs, asset and image signing, and
publication. Windows code signing was skipped.

The [0.6.4 guide](released-0.6.4.md) describes the shipped change.

**Assets** (18):

| File | Verification |
| --- | --- |
| `Metro-0.6.4-linux-x64.tar.gz` + `.sha256` | `Metro-0.6.4-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.6.4-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.6.4-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.6.4-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.6.4-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.6.4/IMAGES.txt)
records these references and the workflow's keyless Sigstore verification
of each digest against the exact source commit.

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.6.4` | `sha256:4ae7eeb6af88afabc5c9ad4e82788ccae681cf2f1f1d746e1d7764f4ef84dd09` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:bf0c83e1c80258e2d2d218557ef38a66778f783ba11b1faf056419931e701e70` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:56fd83a86bbf5007ab145ab8a02dd659e20306721befb75230869ec2da201245` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.6.4` | `sha256:6878f99be0edef79a5cf3d278780ab18b25ec2ebc981c40e98fbd24fd8d636cd` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:b1ed7f0732ee1328bbb88c9e3096f5007bf72562722168963d46031fdfa8a94f` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:b350876302afd03410bab65a0a72029fad9bb150814259853e8416c5bd994524` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.6.4` | `sha256:fa60d10ed5533c0ca50b1525ef0152f81e0fa1eaf482f3320faae45ac3ad275c` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:eb23a2b4b6ebd2d81fec5bbde0cfb9633c656ec5e1ca4ca6f5d10f3ea7de67ce` | `linux/amd64` |

**How it was checked** (2026-11-28, read-only):

```sh
gh release view v0.6.4 --repo wnzn/metro --json tagName,publishedAt,isPrerelease,isDraft,url,assets
gh api repos/wnzn/metro/releases/latest --jq .tag_name
gh api repos/wnzn/metro/git/ref/tags/v0.6.4
gh pr view 24 --repo wnzn/metro --json mergeCommit,url
gh api "repos/wnzn/metro/actions/runs?head_sha=ddbfe421c623292b556f88f2ec7855fd0a9862b5"
gh run view 46090688619 --repo wnzn/metro --json headSha,headBranch,createdAt,event,conclusion,jobs
gh release download v0.6.4 --repo wnzn/metro -p IMAGES.txt -p SHA256SUMS -D <new empty dir>
```

The release lists all 18 asset names and `IMAGES.txt` matched its
checksum in `SHA256SUMS`. No release binary or container was run and no
signature was independently verified in this check. The native Windows
CI runs were unattended, not a desktop or MSI wizard run by a person.
Real vendor accounts and sign-ins remain unverified.

**Release record check** (2026-11-28, local):
`python3 -m unittest discover -s packaging`: 269 tests, 206 passed and
63 skipped.

## Pre-release gate: Metro 0.6.4 (2026-11-28, local)

Local Linux builds only. The checks below preceded publication and did
not use release files or include a native desktop check by a person.

**Agent tool migration** on `fix/agent-tools-migration` (version
0.6.4). A one-time startup migration adds missing `workspace.write` and
`workspace.shell` to saved agent lists that hold all five pre-0.6.3
default runner tools ([details](released-0.6.4.md)).

- First gate, at `7632ec0`: packaging
  `python3 -m unittest discover -s packaging` 206 passed, 63 skipped;
  the locked debug build of `metro-server`, `metro-runner`,
  `metro-connector` and `metro-tui` passed.
- Review: Opus 5.5. It found that the migration appended the tools
  instead of storing the catalogue order the API uses, and that a
  non-text `tools` cell could fail startup; both were fixed, with tests
  for duplicates, Pages and web entries, unknown entries, unreadable
  rows and a new database. No second review has been recorded.
- After the fix: `cargo fmt --check` and
  `cargo clippy --locked --workspace --all-targets -- -D warnings`
  passed. `cargo test --locked --workspace` with
  `METRO_SERVER_BIN=$CARGO_TARGET_DIR/debug/metro-server` (needed
  because the target directory isn't the default): 1,349 passed,
  0 failed, 3 ignored.
- E2e 2/2 passed after the fix: `tests/e2e/shell.py` and
  `tests/e2e/smoke.py`, each with
  `--bin-dir "$CARGO_TARGET_DIR/debug" --timeout 60`. The `shell` run
  starts from a 0.6.2-shaped SQLite fixture (the relevant tables, not a
  database written by a 0.6.2 binary), checks the migrated and narrowed
  lists over the API and exercises the migrated agent's model-facing
  tools.
- **Not verified:** native Windows, or real vendor runs and sign-ins.

## Published: Metro 0.6.3 (2026-11-27, GitHub release v0.6.3)

**What was published.** The stable
[Metro 0.6.3 release](https://github.com/wnzn/metro/releases/tag/v0.6.3)
was published at `2026-11-27T21:39:56Z` (not a draft or prerelease,
marked latest). Tag `v0.6.3` points to
`f5c0cf2221cd7f1c0b6beb076f10ca33a0b6fdc2`, the merge of
[PR #22](https://github.com/wnzn/metro/pull/22).
The only Actions run on that commit is the push to `main`,
[CI 46065803816](https://github.com/wnzn/metro/actions/runs/46065803816)
(created `2026-11-27T20:45:37Z`), which succeeded, including the
release Windows desktop and preview jobs, asset and image signing, and
publication. Windows code signing was skipped.

The [0.6.3 guide](released-0.6.3.md) describes the shipped changes.

**Assets** (18):

| File | Verification |
| --- | --- |
| `Metro-0.6.3-linux-x64.tar.gz` + `.sha256` | `Metro-0.6.3-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.6.3-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.6.3-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.6.3-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.6.3-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.6.3/IMAGES.txt)
records these references and the workflow's keyless Sigstore verification
of each digest against the exact source commit.

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.6.3` | `sha256:6faf7f6cababa941a0026f2102886c734fd424d49cdd7da48a178eb07f3cf753` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:7242a3f5fdbcd1f9916ab1e897427ebee399b0c3141099887ae3c9ea4e9b928b` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:92c950c87945327fa9c28fa028e2eeb88b2ba1e2629cb4fc39217ecb88cbdba6` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.6.3` | `sha256:a373714163a4dc12a125fc5f0e2a99ad7910d652c24ac121d4529abaf79d6e3a` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:ba101761b6280de2e93ea69bb5ca8c4d9984a0718539ed4c17ffc4cc07988072` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:eccdeec1722193d5357b4e029539efe1279ddac3083394af4a2457d2882a2fd5` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.6.3` | `sha256:d8019c51e63d52b24242f74dd8224f422254fe14aa81af3b038628dc6dc85fc7` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:989208510c81c8b4738938938ca27a271463b2c4c42c4de3b2eded81a37354a4` | `linux/amd64` |

**How it was checked** (2026-11-28, read-only):

```sh
gh release view v0.6.3 --repo wnzn/metro --json tagName,publishedAt,isPrerelease,isDraft,url,assets
gh api repos/wnzn/metro/releases/latest --jq .tag_name
gh api repos/wnzn/metro/git/ref/tags/v0.6.3
gh pr view 22 --repo wnzn/metro --json mergeCommit,url
gh api "repos/wnzn/metro/actions/runs?head_sha=f5c0cf2221cd7f1c0b6beb076f10ca33a0b6fdc2"
gh run view 46065803816 --repo wnzn/metro --json headSha,headBranch,createdAt,event,conclusion,jobs
gh release download v0.6.3 --repo wnzn/metro -p IMAGES.txt -p SHA256SUMS -D <new empty dir>
```

The release lists all 18 asset names and `IMAGES.txt` matched its
checksum in `SHA256SUMS`. No release binary or container was run and no
signature was independently verified in this check. The native Windows
CI runs were unattended, not a desktop or MSI wizard run by a person.
Real vendor accounts and sign-ins remain unverified.

**Release record check** (2026-11-28, local):
`python3 -m unittest discover -s packaging`: 269 tests, 206 passed and
63 skipped.

## Pre-release gate: Metro 0.6.3 (2026-11-28, local)

Local Linux builds only. The checks below preceded publication and did
not use release files or include a native desktop check by a person.

**Integrated gate** on `feat/runner-shell-write` at
`c259b0fe304cb7a97477cb1114eeb13db28c3e50`.

- `cargo fmt --check`, Clippy with `-D warnings` and the locked debug
  build passed. `cargo test --locked --workspace`: 1,347 passed, 0
  failed, 3 ignored, across 82 suites.
- E2e 18/18 passed: `agent_pages`, `attachments`, `compaction`,
  `device_connector`, `intelligence`, `library`, `library_reference`,
  `message_lifecycle`, `messaging`, `meta_agent`, `pages`, `schedules`,
  `settings`, `shell`, `smoke`, `threads`, `updates` and `web_search`.
  The reference worker ran locally with a test-only encoder; `updates`
  used separate fixture binaries. The TUI PTY test also passed.
- Packaging: 250 passed, 19 skipped with PyYAML (206 passed, 63 skipped
  without it).
- Desktop: `nsh check` passed; full `nsh test` 1015/1015 on the same
  commit, not rerun for this gate.
- Reviews: Opus 5.5; review fixes are included in the tested commit.
- **Not verified:** native Windows, junction refusal on real Windows,
  or real vendor runs and sign-ins.

**Version bump checks:**

- `python3 -m unittest discover -s packaging`: 206 passed, 63 skipped.
- `cargo check --locked` passed.

## Published: Metro 0.6.2 (2026-11-27, GitHub release v0.6.2)

**What was published.** The stable
[Metro 0.6.2 release](https://github.com/wnzn/metro/releases/tag/v0.6.2)
was published at `2026-11-27T10:59:03Z` (not a draft or prerelease,
marked latest). Tag `v0.6.2` points to
`3c0e4d1db7f1afab1baf096bcf22737f930c8043`, the merge of
[PR #21](https://github.com/wnzn/metro/pull/21).
The only Actions run on that commit is the push to `main`,
[CI 45980066265](https://github.com/wnzn/metro/actions/runs/45980066265)
(created `2026-11-27T10:12:02Z`), which succeeded, including the
release Windows desktop and preview jobs, asset and image signing, and
publication. Windows code signing was skipped.

The [0.6.2 guide](released-0.6.2.md) describes the shipped changes.

**Assets** (18):

| File | Verification |
| --- | --- |
| `Metro-0.6.2-linux-x64.tar.gz` + `.sha256` | `Metro-0.6.2-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.6.2-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.6.2-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.6.2-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.6.2-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.6.2/IMAGES.txt)
records these references and the workflow's keyless Sigstore verification
of each digest against the exact source commit.

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.6.2` | `sha256:a022b296d32c47e3d09c9845595ccd0617fa7ca4ec597cdb9af1e88a79c70457` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:756fa583d7e4319d375511bfa78844706882e0f3e67c8e27ffc58dba4caaf6d2` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:301681a8f9b53e0f476cb0c2cf31322f54f6889868b80005b00f884d24184994` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.6.2` | `sha256:9db2217780daadc05fca3556bf8a52831678e47a5e1c7ae7a2163ecaef1407bc` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:fcbbbb8b0d67486bc5ac454029d880b2d79b2e2c94f0747700a8160c1bc932b6` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:86bc4d9d9f109255472b9e9fd73709f446560e5978afd369137954260aad6541` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.6.2` | `sha256:96929c9315f6944df3e874bbe3db49ea210d38d0182125b60bccff40796eca95` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:24653e43682df1870b159e6d2713ec1ae517f8683f7aedfb19bf9e6cc798fe46` | `linux/amd64` |

**How it was checked** (2026-11-28, read-only):

```sh
gh release view v0.6.2 --repo wnzn/metro --json tagName,publishedAt,isPrerelease,isDraft,url,assets
gh api repos/wnzn/metro/releases/latest --jq .tag_name
gh api repos/wnzn/metro/git/ref/tags/v0.6.2
gh pr view 21 --repo wnzn/metro --json mergeCommit
gh api "repos/wnzn/metro/actions/runs?head_sha=3c0e4d1db7f1afab1baf096bcf22737f930c8043"
gh run view 45980066265 --repo wnzn/metro --json headSha,createdAt,event,conclusion,jobs
gh release download v0.6.2 --repo wnzn/metro -p IMAGES.txt -p SHA256SUMS -D <new empty dir>
```

The release lists all 18 asset names and `IMAGES.txt` matched its
checksum in `SHA256SUMS`. No release binary or container was run and no
signature was independently verified in this check. The native Windows
CI runs were unattended, not a desktop or MSI wizard run by a person.
Real vendor accounts and sign-ins remain unverified.

## Pre-release gate: Metro 0.6.2 (2026-11-27, local)

Local Linux builds only. The checks below preceded publication and did
not use release files or include a native desktop check by a person.

**Integrated gate** on `release/062` at
`6b7e4f7e9de8ebc3a325794d0475f176bf5c5530`, with every lane merged and
review fixes in:

- `cargo fmt`, `cargo clippy -D warnings` and `cargo build` passed.
- `cargo test --workspace`: 1,294 passed, 0 failed, 3 ignored, across 78
  suites.
- E2e 17/17 passed: `agent_pages`, `attachments`, `compaction`,
  `device_connector`, `intelligence`, `library`, `library_reference`,
  `message_lifecycle`, `messaging`, `meta_agent`, `pages`, `schedules`,
  `settings`, `smoke`, `threads`, `updates` and `web_search`.
- Packaging: 206 passed, 63 skipped.
- Desktop: `nsh check` passed; full `nsh test` 992/992 (12m50s).
- Reviews: the Opus 5.5 review found no blockers, 1 major, 5 minor and
  some nits, all fixed in `c52a569..6b7e4f7`; the Opus re-review
  accepted them.

**After the gate**, `cd75165` changed only the classification guidance:
a question or request to the room still gets an agent when it mentions
or is about another person. `metro-server` lib 419 passed, 1 ignored;
`model_routing` 24 and `model_routing_http` 3 passed; e2e `messaging.py`
and `intelligence.py` passed; `cargo fmt --check` and `cargo clippy
--workspace --all-targets -D warnings` passed. The full gate was not
rerun.

Per-lane results below were reported on each lane branch before
integration.

- **Colours lane** (`lane/062-colors`: dropdown text in dark and light).
  99/99 targeted desktop tests and `nsh check` passed; before and after
  screenshots were taken.
- **Classification lane** (`lane/062-classify`: wider Space context,
  thread anchor, *No agent* guidance). `metro-server` lib tests 410
  passed, 1 ignored. Integration tests: `model_routing` 24,
  `message_lifecycle` 28, `replies` 11, `model_routing_http` 18,
  `meta_agent` 11, `api` 21 and `message_time` 5 passed. E2e
  `messaging.py`, `intelligence.py` and `message_lifecycle.py` passed.
  Desktop `RoutingSettings` 13/13.
- **Runner lane** (`lane/062-runner`: built-in desktop runner on any
  signed-in server). `desktop_runner` 10/10, `desktop_local_runner` 3/3,
  `desktop_tools` 11/11, `metro-connector` lib 147/147,
  `desktop_bridge` 7/7, `desktop_local` 4 passed and 1 ignored. Desktop
  `InstalledRunner` 52/52, `RunnerOffer` 49/49, `LocalTools` 14/14,
  `localWorkspace` 13/13, `App` 35/35. Packaging: 269 run OK, 63
  skipped. No Windows run.
- **Install lane** (`lane/062-install`: runner install tabs). Desktop
  `App` 35/35, `SpaceSettings` 28/28, `setupTemplates` 8/8; the generated
  Docker Compose file was validated with `docker compose config`.
- **Steering lane** (`lane/062-steer`: Chat Queue/Steer, Space
  steering). `metro-server` 764 passed, 1 ignored; full desktop
  `nsh test` 976/976.
- **Threads lane** (`lane/062-threads`, after merging `release/062`
  including steering: personal Chat threads). `metro-server` 783 passed,
  1 ignored; e2e `message_lifecycle.py`, `compaction.py` and
  `meta_agent.py` passed; full desktop `nsh test` 990/990.
- **Version bump** (`a1169fd`, 0.6.2). Packaging 206 passed, 63
  skipped; `cargo check` passed.

**Not verified:** any native Windows run in this cycle (including the
desktop by a person and the built-in runner), and any real vendor run,
account or sign-in.

## Published: Metro 0.6.1 (2026-11-27, GitHub release v0.6.1)

**What was published.** The stable
[Metro 0.6.1 release](https://github.com/wnzn/metro/releases/tag/v0.6.1)
was published at `2026-11-27T06:52:28Z` (not a draft or prerelease,
marked latest).
Tag `v0.6.1` points to `5384e8a6d89ebd7ddb20c3b79623d5bd6132868f`,
the merge of [PR #20](https://github.com/wnzn/metro/pull/20).
The only Actions run on that commit is the push to `main`,
[CI 45949761195](https://github.com/wnzn/metro/actions/runs/45949761195)
(created `2026-11-27T06:06:38Z`), which succeeded, including the
release Windows desktop and preview jobs, asset and image signing, and
publication. Windows code signing was skipped.

The [0.6.1 guide](released-0.6.1.md) describes the shipped changes.
The [0.6.2 changes](released-0.6.2.md) are not part of this release.

**Assets** (18):

| File | Verification |
| --- | --- |
| `Metro-0.6.1-linux-x64.tar.gz` + `.sha256` | `Metro-0.6.1-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.6.1-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.6.1-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.6.1-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.6.1-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.6.1/IMAGES.txt)
records these references and the workflow's keyless Sigstore verification
of each digest against the exact source commit.

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.6.1` | `sha256:dbae2cbb40eefe0914936639de7533b53184f7719868f273b2377b71a1995459` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:14f429ecba8ece79346b33fb093c9a7ccb9dcac10cb88f91bb8b3b28996eb745` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:9f5ebedb5b520d08eb984cba7c53e6ff84d0db6b097618e20a1a2f32d81cd494` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.6.1` | `sha256:d74d0b32408fe35da3aefeb17f24f2814a230466a372b0e8a6594b41fda163cc` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:1ab95708981bf2b0c35ad3944cf0a1c05d382b9633e86583a869ec901a445972` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:b91df8bd9f4d3883cee38b8125a823164a7c9c33c2bba8032e0ebfd2a29cbfe9` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.6.1` | `sha256:229b27674ad17463da7c85ea3a8eedd19b1f5318e5dc5fd69c89d034b87f106e` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:347526719759e61d62df93e4c144d64c080efb2a40a18919cda50440c78d6a93` | `linux/amd64` |

**How it was checked** (2026-11-27, read-only):

```sh
gh release view v0.6.1 --repo wnzn/metro --json tagName,publishedAt,isPrerelease,isDraft,url,assets
gh api repos/wnzn/metro/releases/latest --jq .tag_name
gh api repos/wnzn/metro/git/ref/tags/v0.6.1
gh pr view 20 --repo wnzn/metro --json mergeCommit
gh api "repos/wnzn/metro/actions/runs?head_sha=5384e8a6d89ebd7ddb20c3b79623d5bd6132868f"
gh run view 45949761195 --repo wnzn/metro --json headSha,jobs
gh release download v0.6.1 --repo wnzn/metro -p IMAGES.txt -p SHA256SUMS -D <new empty dir>
```

The 18 asset names and eight image references matched the release, and
`IMAGES.txt` matched its checksum in `SHA256SUMS`. No release binary or
container was run and no signature was independently verified in this
check. The native Windows CI runs for 0.6.1 are unattended, not a
desktop or MSI wizard run by a person on native Windows. Real vendor
accounts and sign-ins remain unverified.

## Source only: Metro 0.6.1 lanes (2026-11-27, local)

Lane runs on local builds, reported by each lane; not release files, a
native desktop check by a person or a publication gate.

- **Messages lane** (`1c8c9dc`: message deletion, System One decisions
  after posting, with later review fixes). `cargo test -p metro-server`
  passed 754 tests, including `tests/message_lifecycle.rs`.
  The e2e scripts `smoke.py`, `threads.py`, `messaging.py`,
  `intelligence.py`, `schedules.py`, `meta_agent.py`, `attachments.py`,
  `compaction.py` and the new `message_lifecycle.py` passed. Desktop
  `nsh test` passed 972/972. Latency, with a scripted System One that
  takes 1,000 ms: a deferred message was visible to another member
  1–2 ms after the POST, against about 1,022 ms for the waiting POST.
- **Polish lane** (`5806e0b`, `5b58064`: composer hint, no-reply row,
  runner wording, Settings spacing). Desktop `nsh test` passed 956/956.
- **Runner lane** (`0abfc38` and later commits on `lane/061-runner`). `cargo test` for the runner, server and
  connector crates: 1,041 passed, 0 failed, 3 ignored. E2e `smoke.py`,
  `threads.py` and `settings.py` passed. Install-lock flakes went from
  3/60 lib runs and 12/40 `self_update` runs to 0/150 and 0/60. The new
  `tests/desktop_local_runner.rs` passed on Linux and as an
  `x86_64-pc-windows-gnu` build under Wine 10. It is added to the
  release workflow's Windows job, and it passed on native Windows in CI
  (below). The reported Windows **Test runner** timeout wasn't reproduced.

**Final gate on the merged branch** (`29912b6` on `fix/061-polish`,
2026-11-27, Linux, local; source only, not a release):

- Rust formatting and Clippy with `-D warnings` passed.
  `cargo test --workspace --locked`: 1,259 passed, 0 failed, 3 ignored.
- E2e: 17/17 scripts passed, including the feature-gated `updates.py`
  and the offline Docker `library_reference.py`.
- Updater `desktop_update` stress: 10/10 runs (290 case passes).
- Packaging: ShellCheck clean, 259 passed and 10 skipped; release
  signatures 17 passed, 1 skipped; Windows signing 41 passed, 0 skipped.
- Desktop: `nsh check` passed; CI-mode `nsh test` 972 passed, 0 failed,
  across 73 files.
- Workspace example and the TUI PTY test passed; admin browser tests
  30/30; offline media protocol 83/83.
- Latency with a 1,000 ms scripted System One: the message was visible
  about 2 ms after the POST, against about 1,021 ms when waiting.
- Reviews: Opus 5.5 only for this run, by the maintainer's decision,
  plus one earlier Astra 6.2 review whose findings were fixed. The final
  Opus 5.5 review found no blockers or major issues.
- **Not verified:** the desktop on native Windows by a person (the
  reported Windows **Test runner** timeout wasn't reproduced; such
  failures now report a reason), and real vendor accounts and sign-ins.

**CI on PR #20** (GitHub, 2026-11-27). Run
[45944072172](https://github.com/wnzn/metro/actions/runs/45944072172)
on head `4fad361` (pull request event) succeeded; every job passed or
was skipped by design (`release-policy`, `release`, `publish`). The
native Windows job `package-smoke / desktop-windows` (`windows-2025`,
05:10:39Z–05:33:20Z) ran the new step
`cargo test --locked --release --target x86_64-pc-windows-msvc -p metro-server --test desktop_local_runner --test desktop_tools --test desktop_runner`:
`desktop_local_runner` 2 passed, `desktop_runner` 9 passed and
`desktop_tools` 11 passed, 0 failed. This is unattended CI with a fresh
profile, not a desktop run by a person. The earlier run
[45942687192](https://github.com/wnzn/metro/actions/runs/45942687192)
(head `dd1952e`) failed `package-smoke / desktop-linux` with
`unapproved renderer asset: src/ui/icons/trash.svg`, fixed in `4fad361`
(`ICON_MODULES` in `packaging/package.py`); its Windows job was
cancelled while building that step, before any of its tests ran.

```sh
gh run view 45944072172 --repo wnzn/metro --json conclusion,headSha,jobs
gh api repos/wnzn/metro/actions/jobs/140325090204/logs | grep "test result"
gh run view 45942687192 --repo wnzn/metro --json conclusion,headSha,jobs
```

## Published: Metro 0.6.0 (2026-11-26, GitHub release v0.6.0)

**What was published.** The stable
[Metro 0.6.0 release](https://github.com/wnzn/metro/releases/tag/v0.6.0)
was published at `2026-11-26T03:13:02Z` (not a draft or prerelease,
marked latest).
Tag `v0.6.0` points to `430c835e841e8f680a0042268d00fb6a9894cdc1`,
the merge of [PR #19](https://github.com/wnzn/metro/pull/19).
The only Actions run on that commit is the push to `main`,
[CI 45737693549](https://github.com/wnzn/metro/actions/runs/45737693549)
(created `2026-11-26T01:43:40Z`), which succeeded, including the native
Windows preview gate, asset and image signing, and publication. Windows
code signing was skipped.

The [0.6.0 guide](released-0.6.0.md) describes the shipped changes.
The [0.6.1 changes](released-0.6.1.md) came in the next release.

**Assets** (18):

| File | Verification |
| --- | --- |
| `Metro-0.6.0-linux-x64.tar.gz` + `.sha256` | `Metro-0.6.0-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.6.0-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.6.0-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.6.0-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.6.0-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.6.0/IMAGES.txt)
records these references and the workflow's keyless Sigstore verification
of each digest against the exact source commit.

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.6.0` | `sha256:afa42b353cc5c10d7baabf7e1a3edbf56501448282b3103a6700af87d2ea9dc6` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:6db8948addf07279c62d5209f57baa20ddf5da85085c7ee324335eef2c1401e9` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:81e3a42c57f8bdeebd78e27e8c75b06ccb906c5b71d9b71b707c2796f65106a1` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.6.0` | `sha256:43f980eb451a1953055b593da7967b3825e0eb1cbf3cb059b8a8c22e7a019d7b` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:0e16c8b1f8a016b9837c64d4e4c108cb4e6cd7d4f9ef7bb32724c154b1a73789` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:6462b36f6eda72b734898873d0a321bf4c43db20e02e56704aa03398cbb062a6` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.6.0` | `sha256:46eee95152e8166ae63c6b60ff4e092b3cae4309766f20ecd332221de923a31e` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:b81c579e2c876ae7979f0e73707d27b91131e58f1434d1dfa9e33051a7863928` | `linux/amd64` |

**How it was checked** (2026-11-27, read-only):

```sh
gh release view v0.6.0 --repo wnzn/metro --json tagName,publishedAt,isPrerelease,isDraft,url,assets
gh api repos/wnzn/metro/releases/latest --jq .tag_name
gh api repos/wnzn/metro/git/ref/tags/v0.6.0
gh pr view 19 --repo wnzn/metro --json mergeCommit
gh api "repos/wnzn/metro/actions/runs?head_sha=430c835e841e8f680a0042268d00fb6a9894cdc1"
gh run view 45737693549 --repo wnzn/metro --json conclusion,jobs
gh release download v0.6.0 --repo wnzn/metro -p IMAGES.txt -p SHA256SUMS -D <new empty dir>
```

The 18 asset names and eight image references matched the release, and
`IMAGES.txt` matched its checksum in `SHA256SUMS`. No release binary or
container was run and no signature was independently verified in this
check. The Windows CI gate is unattended, not a desktop or MSI wizard run
by a person on native Windows. Real vendor accounts and sign-ins remain
unverified.

## Published: Metro 0.5.1 (2026-11-26, GitHub release v0.5.1)

**What was published.** The stable
[Metro 0.5.1 release](https://github.com/wnzn/metro/releases/tag/v0.5.1)
was published at `2026-11-26T00:41:30Z` (not a draft or prerelease,
marked latest).
Tag `v0.5.1` points to `5120c5225c0eb173ef5122bd61f1d6cd1dde6cf8`,
the merge of [PR #18](https://github.com/wnzn/metro/pull/18).
The push to `main` ran
[CI 45725172627](https://github.com/wnzn/metro/actions/runs/45725172627)
successfully, including the native Windows preview gate, asset and image
signing, and publication. Windows code signing was skipped.

The [0.5.1 Pages guide](released-0.5.1.md) describes the shipped changes.
The [0.6.0 changes](released-0.6.0.md) are not part of this release.

**Assets** (18):

| File | Verification |
| --- | --- |
| `Metro-0.5.1-linux-x64.tar.gz` + `.sha256` | `Metro-0.5.1-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.5.1-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.5.1-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.5.1-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.5.1-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.5.1/IMAGES.txt)
records these references and the workflow's keyless Sigstore verification
of each digest against the exact source commit.

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.5.1` | `sha256:2c5502775dd0f1b5dce5a7dc1814c43268951d9817af166b388e27b644878a35` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:5409378f1c6088d260b78f1b43d2f269092d82e9982867c6852ff33a1c848245` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:fe12ec320d92d84ed819942611922e0edc8ac087e416407c6cb9a4d5c890d93b` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.5.1` | `sha256:d1281ae24eb85515b83db1e910519f1d7d3f53a85c8a35b1f8b61f7026cedcf2` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:b52235d809bc275e7cb4e3636fe91dd37dfcc3e6f67cec0c46fd471cec1f7b19` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:0da649943e36080fbc463a47c93bd26a51f6cfa6353016a00e0652ebc0711d22` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.5.1` | `sha256:4f7eb84ac17aafa60695522c25544a17e335366ab74cdf8698faa5e66920aa8f` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:63e6cfbf64dc527d193b64255b52ae279e31a46323f239b032b8d7fa172c9d89` | `linux/amd64` |

**How it was checked** (2026-11-26, read-only):

```sh
gh release view v0.5.1 --repo wnzn/metro --json tagName,publishedAt,isPrerelease,isDraft,url,assets
gh api repos/wnzn/metro/releases/latest --jq .tag_name
gh api repos/wnzn/metro/git/ref/tags/v0.5.1
gh pr view 18 --repo wnzn/metro --json mergeCommit
gh run view 45725172627 --repo wnzn/metro --json conclusion,event,headSha,jobs
gh release download v0.5.1 --repo wnzn/metro --pattern IMAGES.txt --output -
gh release download v0.5.1 --repo wnzn/metro --pattern SHA256SUMS --output -
```

The 18 asset names and eight image references matched the release, and
`IMAGES.txt` matched its checksum in `SHA256SUMS`. No release binary or
container was run and no signature was independently verified in this
check. The Windows CI gate is unattended, not a desktop or MSI wizard run
by a person on native Windows. Real vendor accounts and sign-ins remain
unverified.

## Source-only 0.6.0 polish check (2026-11-26)

At `f2a57d2`, 29 focused NSH tests passed for thread replies, commands,
model controls and DMs. The picker regression caught the old layout:
the Ask agent button intercepted a press on the picker’s chevron.
The full desktop suite passed 956/956 from a read-only `git archive` of
the same commit, including `crates/url-policy/testdata`.
The offline `metro-server` suite passed 704 tests (one ignored),
including a scheduled Chat turn posting as the owner's display name
with the same stable ID. `nsh check`, Rust formatting and offline
workspace Clippy passed. The publication docs passed 513 local link
and heading-anchor checks; `git diff --check` passed.

## Source-only documentation check for 0.6.0 (2026-11-26)

The docs lane checked its descriptions against integration source
`6efd0aa`, verified local Markdown paths and heading anchors in `docs/`,
`README.md` and `AGENTS.md`, and ran `git diff --check`. This was a
documentation check, not a runtime, native desktop or publication gate.

## Published: Metro 0.5.0 (2026-11-25, GitHub release v0.5.0)

**What was published.** The stable
[Metro 0.5.0 release](https://github.com/wnzn/metro/releases/tag/v0.5.0)
was published at `2026-11-25T20:56:24Z` (not a draft or prerelease,
marked latest).
Tag `v0.5.0` points to `6a038f15dbc6b02d1b29e2aabc3faf942f8601a8`,
the merge of [PR #17](https://github.com/wnzn/metro/pull/17).
The push to `main` ran
[CI 45692417663](https://github.com/wnzn/metro/actions/runs/45692417663)
successfully, including the native Windows preview gate, asset and
image signing, and publication. Windows code signing was skipped.
The Windows preview job installed the unsigned MSI, checked the payload,
started the server, uninstalled it, and passed its native MSI tests.

The [0.5.0 feature guide](released-0.5.0.md) describes the shipped
changes. The [local desktop gate at b444379](#source-only-final-local-acceptance-at-b444379)
and [bounded backend gate at 2cb1beb](#source-only-bounded-backend-gate-at-2cb1beb)
remain evidence for those source cuts, not runs of the published files.
[Later Pages work](released-0.5.1.md) is not part of this release.

**Assets** (18):

| File | Verification |
| --- | --- |
| `Metro-0.5.0-linux-x64.tar.gz` + `.sha256` | `Metro-0.5.0-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.5.0-windows-x64.zip` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-0.5.0-windows-x64.unsigned-preview.msi` + `.sha256` | No Authenticode; check against the signed manifest |
| `Metro-runner-0.5.0-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.5.0-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | Listed in `SHA256SUMS`; the PowerShell scripts have no Authenticode |
| `IMAGES.txt` | Listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images.** Pin by digest; there is no `latest` tag. The release's
[`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.5.0/IMAGES.txt)
records these references and the workflow's keyless Sigstore verification
of each digest against the exact source commit.

| Reference | Digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.5.0` | `sha256:74adbea115a470850fd61edde837db74d903b1e91024d85eb1d3dd467d20efe2` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-server` | `sha256:029c52d8723a549ad3de56d4cc3f585b6114e0d9803e64dd73e20fcde3c3269d` | `linux/amd64` |
| `ghcr.io/wnzn/metro-server` | `sha256:930517b2b499513a8c6ffd205e577e8f7706c2cc2d0edb19cc4c516911bc6e7e` | `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.5.0` | `sha256:2f46e87aa518b1e913382eaf7894ad03820e19d615838b081b3ff02871d3ea6d` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:94fe8ab611da48faae332905d58f141940365348fc77aa0209518e43119bbfb5` | `linux/amd64` |
| `ghcr.io/wnzn/metro-runner` | `sha256:60c77c536f56b516d66ee84d16d61321f66ddbaa33dfe68b3b6ffe7683b5c039` | `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.5.0` | `sha256:3ecf521cc3c7ca0e48c265286810a87a643480f697542ff59b1f0023d514cc65` | `linux/amd64` (no weights) |
| `ghcr.io/wnzn/metro-embeddinggemma2` | `sha256:540e6a0d8bad9d5ed5fe962c77e888866dfb4e96e3ba1d9a7ac7340d5f70a111` | `linux/amd64` |

**How it was checked** (2026-11-26, docs lane, read-only):

```sh
gh release view v0.5.0 --repo wnzn/metro --json assets,tagName,publishedAt,isDraft,isPrerelease,targetCommitish
gh api repos/wnzn/metro/releases/latest --jq .tag_name
gh api repos/wnzn/metro/git/ref/tags/v0.5.0
gh pr view 17 --repo wnzn/metro --json mergeCommit
gh run view 45692417663 --repo wnzn/metro --json conclusion,event,headSha,jobs
gh release download v0.5.0 --repo wnzn/metro --pattern IMAGES.txt --output -
gh release download v0.5.0 --repo wnzn/metro --pattern SHA256SUMS --output -
```

Local Markdown links and anchors and `git diff --check` passed for this
documentation change. No release binary or container was run and no
signature was independently verified in this check. The Windows CI gate
is unattended, not a desktop or MSI wizard run by a person on native
Windows. Real vendor accounts and sign-ins remain unverified.

## Published: Metro 0.4.0 (2026-11-25, GitHub release v0.4.0)

**What was published.** The GitHub release
[Metro 0.4.0](https://github.com/wnzn/metro/releases/tag/v0.4.0), tag
`v0.4.0`, public (not a draft, not a prerelease, marked latest), published
2026-11-25T06:58:45Z by `github-actions[bot]`. The tag points at commit
`1a743e59d4ec6c1da85d09d92c99457561f64e55` (the merge of pull request #15,
the 0.4.0 bump on `main`). It was made by the push-to-`main` CI run
[45560122825](https://github.com/wnzn/metro/actions/runs/45560122825)
(conclusion `success`). `release-policy` decided `release=true`,
`state=new`, `version=0.4.0`, `prerelease=false`,
`windows_signing=unsigned`. The jobs `release / *`,
`release / windows-distribution / seed` and `/ preview`,
`publish / authorize`, `/ tag`, `/ assets`, `/ images / guard`,
`/ images / build` (amd64, arm64), `/ images / media`,
`/ images / publish`, `/ images / sign`, `/ sign / authorize`, `/ sign / sign`
and `/ publish` all passed; `publish / windows-sign` was skipped (Windows
unsigned). The pull request's own CI (run 45558661121) passed before the
merge.

It contains everything on `main` up to `1a743e5`, including the source of
the [staged gate at 4175475](#staged-spaces-with-several-agents-per-connection-model-lists-and-the-desktop-redesign-at-4175475-2026-11-25-project-manager-local)
(several agents per Space, per-connection model lists, the desktop
redesign) and the providers settings redesign (pull request #13). That
gate ran on local builds, not on these release files.

**Assets** (18):

| File | Signature |
| --- | --- |
| `Metro-0.4.0-linux-x64.tar.gz` + `.sha256` | `Metro-0.4.0-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.4.0-windows-x64.zip` + `.sha256` | none (no Authenticode) |
| `Metro-0.4.0-windows-x64.unsigned-preview.msi` + `.sha256` | none (no Authenticode) |
| `Metro-runner-0.4.0-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.4.0-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | none of their own; listed in `SHA256SUMS` |
| `IMAGES.txt` | listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images** (public on GHCR, from `IMAGES.txt`; no `latest` tag):

| Reference | Index digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.4.0` | `sha256:2bc9dd1b1ed45a91235299793200ceb517b0e927e920e8963fa303611ec0802c` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.4.0` | `sha256:a3f12f00eea1bea5061eaa370da49108b756465f88fe9eea0f50c6681772d0b6` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.4.0` | `sha256:a0c322d7135c08442b09065b28b4efb82b1959999b6f7f7c61592113a1494853` | `linux/amd64` (no weights) |

**How it was checked** (2026-11-25, release lane, from a Debian 13 host; no
downloaded file was executed):

```sh
gh release view v0.4.0 --repo wnzn/metro \
  --json tagName,publishedAt,assets,targetCommitish,isDraft,isPrerelease   # 18 assets, isDraft false, isPrerelease false
gh release list --repo wnzn/metro                                          # "Metro 0.4.0  Latest  v0.4.0", then "Metro 0.3.2  v0.3.2"
gh api repos/wnzn/metro/git/ref/tags/v0.4.0                                # commit 1a743e59…
git ls-remote --tags origin                                                # v0.3.1 a033e85, v0.3.2 d943797, v0.4.0 1a743e5
gh run view 45560122825 --repo wnzn/metro --json jobs                      # the jobs above, all success
# Anonymous GHCR pull token, then HEAD on /v2/wnzn/<image>/manifests/v0.4.0:
#   HTTP 200 for all three images; docker-content-digest equals IMAGES.txt;
#   the index lists the platforms above
gh release download v0.4.0 --repo wnzn/metro …   # all 18 assets into a fresh, empty ~/.cache dir
sha256sum -c SHA256SUMS                                                    # all 14 entries OK
sha256sum -c <each>.sha256                                                 # the 4 archives (with the MSI): OK
```

- The `SHA256SUMS.sigstore.json` bundle (Sigstore bundle v0.3, one Rekor
  entry, log index 4095390086) signs a SHA-256 digest equal to
  `SHA256SUMS`'s (`51deb6a7…b5da`). Its Fulcio certificate names
  `https://github.com/wnzn/metro/.github/workflows/sign-release-assets.yml@refs/heads/main`,
  issuer `https://token.actions.githubusercontent.com`, ref
  `refs/heads/main`, commit `1a743e59…`, the calling workflow
  `ci.yml@refs/heads/main` and run 45560122825 attempt 1. That was read
  from the certificate with `openssl x509`; **`cosign verify-blob` wasn't
  run** here (cosign isn't installed), so the signature itself and the
  Rekor inclusion weren't checked by this run.
- The image signatures weren't checked with `cosign verify` here either.
  `IMAGES.txt` states the release workflow verified them against
  `release-images.yml@refs/heads/main` and commit `1a743e59…`, and the
  run's `publish / images / sign` job passed.
- Listing the archives (no extraction run): the Linux archive holds
  `Metro`, `metro-server`, `metro-tui`, `ui/Metro`, `install-desktop`,
  `START.txt` and `RELEASE.json`; the Windows ZIP holds `Metro.exe`,
  `metro-server.exe`, `metro-tui.exe`, `ui/Metro.exe`, `START.txt` and
  `RELEASE.json`; the runner archive holds `metro-runner`, `run-runner`,
  `START.txt`, `RELEASE.json` and its licence notices.

**Windows in the release run.** `release / windows-distribution / preview`
ran on a GitHub Windows runner and passed every step: it assembled and
verified the preview, installed the unsigned MSI into a chosen folder,
checked the payload, ran the server and uninstalled it, checked that the
legacy script refuses to install next to the MSI, and ran the MSI lane's
native tests (fixtures, upgrade, repair, downgrade, uninstall). All
unattended.

**Not verified:** the desktop app or the MSI wizard on screen on native
Windows, by a person; any start of the released binaries or images (not
run here); `cosign` verification of the file or image signatures by
anyone outside the release workflow; macOS (not built); real vendor
accounts and sign-ins; pretrained `google/embeddinggemma-2` ranking.
Windows files carry no Authenticode signature.

## Source only: documentation cut at d82c07f

The documentation that later became the [0.5.0 feature guide](released-0.5.0.md)
was checked against merged source
`d82c07fed0e4232a45154066ec8430eb2f11ae70`. The documentation pass
checked local Markdown links and anchors and ran `git diff --check`.
It did not run builds, runtime tests, live services, or release checks.
The updater results below belong to the earlier cuts named there;
they are not acceptance for this source.

The first docs review was checked against that same cutoff and the local
`v0.4.0` tag at `1a743e59d4ec6c1da85d09d92c99457561f64e55`. The tagged
source lists six Settings sections, including Monitoring. Its workflows
distinguish unattended `windows-2025` MSI and connector fixture checks
from the earlier Wine GUI smoke tests. Neither is a GUI verification
by a person on native Windows. No runtime checks were rerun.

The second docs review checked the web-tool contract at the same cutoff:
accepted arguments and event summaries, current-run model output, URL
provenance and host checks, and the hosted MCP initialization sequence.
This was local source inspection, not a live provider or retention test.

**Runtime copy findings at this earlier cut (no code change in that pass):**

- Web Search and About & updates → Privacy use singular provider
  wording and refer to “this computer.” Explain that any contacted
  provider may receive the arguments after setup, the server relays
  the job and bounded results, and the serving device may be another
  online device of the same account. Distinguish stored activity from
  current-run tool output and avoid promising public-only destinations
  or provider retention limits. Align Model choices' privacy summary,
  and don't promise that adding a free key raises a vendor's limits.
- Model connections' **Test and save** explains when the endpoint
  changes, but not that the test sends the configured key to the
  candidate even if the save fails. Disclose that before the test.
- The Page confirmation shows the clicked action and says the choice
  is remembered for that page version. Say explicitly that it also
  covers other buttons in the version.

The entries below distinguish the later UX integration from this
historical review.

## Source only: interim gate and startup evidence

- **Interim desktop gate, `141a89ff131f8c1f99fdfcdb0d234f5d81a6ae12`.**
  The archived full offline `nsh test` log and JUnit receipt agree:
  **678/678 passed**, with no failures, errors or skips. This gate covers
  the integration at that commit, not the later feature cut or a final
  combined release matrix.
- **Startup fixture replay.** The same `startup-metrics.test.tsx`
  fixture (SHA-256
  `3c2a299abbf676e2d962e51793dfd65c40ad83d5fbb8f303f034e0ec3fb51c2e`)
  passed all four cases on each Git archive: standalone startup
  `f51117cf87f7c869a6ed46901e6d0a0607f79462` and startup with the
  conversation lanes merged at `5fcd434bc97ec6237a83a783c355c4e6a456a029`.
  The replay ran `nsh test .nsh/startup-metrics.test.tsx --verbose`
  with headless NSH 0.6.1 (`2f51d86`) in an isolated network namespace.
  The fixture sampled virtual time every 10 ms through 700 ms for the
  remembered-room cases and 950 ms for the empty-Chat cases. Its zero
  sample followed the fixture's **Connect** press or, for the local
  case, the NSH harness's app-open call. Request counts are arrivals
  at the mock Metro server within those windows; bridge status reads
  are counted separately.

  | Fixture | Shell / first room text, virtual ms (both archives) | Server arrivals at `f51117c` | Server arrivals at `5fcd434` |
  | --- | --- | ---: | ---: |
  | Saved remote room | 70 / 360 | 10 | 12 |
  | Local remembered room | 150 / 450 | 10 | 12 |
  | Empty Chat, no operator model | — | 9 | 9 |
  | Empty Chat, operator model | — | 8 | 8 |

  Each room fixture logged one separate bridge status read. These
  are controlled fixture observations, not native launch or live
  network timings, and not measurements of `cf5fd97` or `2cb1beb`.
- **Pre-UX docs cutoff, `2cb1bebf55f06a168161404c1496fd9f20442a93`.**
  The source preview was advanced after checking the
  merged Space settings, guarded runner and token routes, mentions and
  Dispatch, sender notices, startup, and Space deletion code. The
  docs lane verified the local 0.4.0 tag and kept the published release
  record unchanged. It ran local Markdown/link and diff checks only.

The full UX review at `2cb1beb` identified the issues addressed by the
later UX integration below. The admin browser fixture in that review did
not yield a usable result; the backend gate's mocked Chromium result is
a separate run.

**Pre-UX desktop check at `2cb1beb`: 862/863 passed.** The offline full
NSH run and an isolated rerun both failed the same stale selector in
[`Activity.test.tsx`](../apps/desktop/src/features/activity/Activity.test.tsx):
it expected the whole `@agent` question in one text node, but the
renderer split the mention from the message text. This is not a
passing desktop gate.

## Source only: reviewed UX integration at b444379

The documentation that later became the [0.5.0 feature guide](released-0.5.0.md) described
`b44437956e73f2eaa6e8a4d62102352139fa67d2`. This local integration
includes the reviewed startup HTTP consent, runner selection and Space
deletion warning, exact **Follow up** confirmation and verification,
Page version approval, and Web Activity wording. It also updates the
stale Activity selector for text split across mention spans.

- **Scoped desktop evidence:** The startup fix author checked the
  startup consent fixture offline in GTK/Xvfb at **720×480** and
  **1280×800** on `4f37cdeb9845297c607ac149b4467a34913f8eb3`.
  Scoped offline headless NSH checks and reviews covered the desktop
  changes on their respective lanes. These are not a full desktop
  run on `b444379`, a screen-reader check, or native Windows verification.
- **Backend continuity:** The backend, workflows and backend test
  files are unchanged from `2cb1beb`; `crates/` still has tree
  `7242f3cb5a77486e51b43c3cad864499737572bb`. The bounded backend
  result below remains attributed to `2cb1beb`; it was not rerun
  for this docs update.

## Source only: final local acceptance at b444379

- **Full desktop gate:** The immutable source archive of
  `b44437956e73f2eaa6e8a4d62102352139fa67d2` passed **894/894 unique
  tests across 67 files**, with no failures, errors, skips or duplicates.
  The console log and JUnit receipt agree, including the Activity test
  that was the sole failure at `2cb1beb`. From `apps/desktop`, the run
  used `TZ=Asia/Manila nsh test . --junit ../../full.junit.xml` with
  headless NSH 0.6.1 (`2f51d86`); JUnit recorded **685.440 s**. This
  offline headless gate is separate from the scoped GTK/Xvfb startup
  consent evidence above.
- **Backend and supporting checks:** The [bounded backend gate](#source-only-bounded-backend-gate-at-2cb1beb)
  remains attributed to `2cb1bebf55f06a168161404c1496fd9f20442a93`.
  The backend, packaging, workflows and backend e2e sources are
  unchanged at `b444379`; `crates/` still has tree
  `7242f3cb5a77486e51b43c3cad864499737572bb`. Rust, loopback e2e and
  isolated updater, packaging and signing fixtures, mocked Chromium,
  and workflow tooling results were not rerun or reattributed.

This closes local desktop acceptance alongside the bounded backend
result, not release sign-off. Its exclusions still apply, including
Docker, hosted CI, live services and distribution, native Windows
and macOS, separate TUI and media-reference checks, and screen-reader
verification. No push, deployment, or publication is implied.

## Source only: bounded backend gate at 2cb1beb

The verified local backend gate ran on
`2cb1bebf55f06a168161404c1496fd9f20442a93`, Git tree
`8a84fc0e36ccd285d45c496be8fc3ee528740fbf`, with `crates/` tree
`7242f3cb5a77486e51b43c3cad864499737572bb`. It used Rust, Cargo and
Clippy 1.98.1 in an isolated loopback-only network namespace without
deployment credentials. This is not the earlier **678/678** desktop
gate at `141a89f`, a new desktop result, or release sign-off.

- **Rust:** One locked, offline test run across `metro-server`,
  `metro-connector`, `metro-runner`, `metro-auth`, `metro-url-policy`,
  `metro-release` and `metro-model-protocol` passed **1,092 unique
  cases** including doctests, with **0 failed, 3 ignored and 6
  Docker-dependent tests excluded**. The normal server, runner and
  connector built offline. `cargo fmt --all -- --check` and strict
  `cargo clippy --locked --offline --all-targets … -- -D warnings`
  passed for the recorded scope (Clippy: those seven packages).
- **Loopback e2e:** The normal binaries passed all 11 scripts:
  `smoke`, `settings`, `attachments`, `pages`, `device_connector`,
  `threads`, `intelligence`, `agent_pages`, `web_search`, `library`
  and `schedules`. These are the scripts in [`tests/e2e`](../tests/e2e).
  The audited normal binaries had neither the test-release feature
  nor the fixture verifier markers. The gate then freshly built
  server and runner executables in a separate target with
  `metro-server/e2e-test-release,metro-runner/e2e-test-release` and ran
  [`updates.py`](../tests/e2e/updates.py) only against those binaries.
  It passed owner-only update, in-place upgrade, refusal to claim
  work during unsafe journal or rollback states, and rollback of a
  crash-loop version after three restarts. This did not contact the
  live release service or demonstrate live signed distribution.
- **Packaging and tooling:** The Python suites in
  [`packaging`](../packaging), [`release-signatures`](../packaging/release-signatures)
  and [`windows-signing`](../packaging/windows-signing) passed **316**
  tests with **11 skipped**, using PowerShell on Linux where needed.
  ShellCheck, actionlint, the full-SHA action pin check and the
  example workspace check passed. The
  [`admin.browser-test.mjs`](../crates/server/src/admin_web/admin.browser-test.mjs)
  mocked Chromium admin API suite passed **30** checks, separate from
  the inconclusive browser attempt in the UX review.

**Not verified by this gate:** Docker sandbox execution or container
images; native Windows or macOS installs and signing; hosted CI or an
actual release run; live auth, providers, signing or updates; live
hourly recurrence; the media-reference e2e; or the separate desktop,
TUI and UI matrices.

## Source only: updater lane and reviewed integration (2026-11-25, local)

Local merge on `lane/updates-backend` of approved updater
`8ee22c9a67530ccef1a9be0761bfbb821518eb0f` and reviewed integration
`02a0cb73c78347c07d7da1e213307bf6505a9bef`. No integration branch update,
push, deployment, or release.

- `cargo build --locked --workspace` and formatting passed with normal
  features. The normal binaries passed `smoke`, `pages`, `agent_pages`,
  `web_search`, `settings`, `device_connector`, `intelligence`, and
  `library` end to end.
- Locked tests for release, URL policy, model protocol, connector,
  desktop, runner, server, and TUI: 1,034 passed, 3 ignored. Strict
  workspace Clippy (`--all-targets -- -D warnings`) passed.
- `tests/e2e/updates.py` passed against separately built fixture server
  and runner binaries. A build combining the `e2e` verifier feature with
  `METRO_RELEASE_CHANNEL=release` was refused at compile time as intended.
- The installer suite passed 41/41 (PowerShell ran on Linux). It covered
  the published installer locks and the case where an installed runner
  script knows self-update but predates the HTTP and proxy handling.
- The admin browser suite passed 27/27 in
  `mcr.microsoft.com/playwright:v1.58.2-noble`. The unmodified integration
  tip reproduced a second-tab consent test failure. The merged test
  enables Page events and waits for the correct origin and consent UI;
  this did not change the panel's credential or consent behavior.

The connector and launcher passed an offline locked
`x86_64-pc-windows-gnu` check with pre-existing connector warnings.
Windows updates remain manual-only. Native Windows MSI and helper death,
live TUF refresh, and a published-to-published update were not tested.
The legacy installer and shared-workspace recovery limits below still apply.

## Source only: shared-workspace updater re-review (2026-11-25, local)

Verified on `lane/updates-backend` at `d57420e`, after `b451766`. This is
unreleased source; nothing was pushed, merged, or deployed.

- The Linux watchdog keeps the original `instance.lock` through the
  trial handoff and rollback. The trial launcher verifies the handoff
  against its parent and the workspace journal. The bundled server
  inherits both the instance lock and the local workspace lease.
  A portable launcher was refused before opening a workspace on the
  same data root. In a separate fixture the bundled server outlived the
  trial launcher: an independent holder of the old lock protocol could
  not become primary, and the watchdog preserved the database, backup,
  and journals instead of restoring over the live writer.
- The desktop's durable floor survived both expiry of its cached
  verification lease and absence of the cached status. A lower signed
  release was not offered; the pending stage was retained until it
  could be revalidated. The admin notice used the runner's shared-floor
  decision: a below-floor release remained history with no update link
  or image instructions.
- 71 focused locked Rust tests passed; one child-process helper was
  ignored as a standalone test and invoked by its parent test. These
  suites included the published Linux installer lock regressions.
  Formatting, strict Clippy, and the admin browser suite (22/22) passed.
  `tests/e2e/updates.py` passed with separate test-release binaries. A
  damaged or unprotected runner journal was left unchanged and the
  runner exited with status 75 before sending a claim.

**Manual recovery and legacy limits.** If a trial loses its watchdog and
continuous exclusion cannot be proved, Metro does not restore on restart.
The `desktop-update.json` gate and backup are kept. Stop Metro and its
bundled server, keep both database copies, and resolve the installation
and data together before resuming. Old launchers honor `instance.lock`
while it is held but do not read the durable gate after the lock is
released; do not run them against a workspace pending manual recovery.
A server already orphaned by an older launcher did not inherit the new
guards; older launchers and servers must be stopped before updating.
Earlier installer migration restrictions still apply.

Windows remains manual-only. The connector and launcher checked for
`x86_64-pc-windows-gnu`, with pre-existing connector warnings. Native
Windows MSI and helper-death tests remain deferred. No live update or
TUF refresh was run.

## Source only: updater re-review (2026-11-25, local)

Verified locally on `lane/updates-backend` at `92979ca`, after `916f8da`.
None of this is in Metro 0.4.0. Nothing was deployed, pushed, or merged.

**Migration and recovery limits.** Linux desktop in-app updates and Linux
runner self-update require an explicit migration. With the app or runner
stopped and no installer running, use the installer and verified prebuilt
archive for the build that includes these changes:
`update --archive FILE --migrate-update-lock`. Retire old installer copies
before restarting. The new lock excludes 0.4.0 operations that take `.lock`;
published runner `configure` and `uninstall` and Windows script `Uninstall`
bypass it. The migration does not make those old commands safe to run
concurrently.

Windows script and MSI updates are manual-only. The launcher won't start an
MSI helper. If an old journal leaves completion uncertain, Metro stops
before opening the workspace and preserves both the journal and the backup.
Confirm the Windows Installer transaction has ended and resolve the
installation and data manually before restarting. A dead helper PID is
not proof. Unowned backups from older Metro builds are not consumed.

**Local checks.**

- Locked all-features tests for `metro-release`, `metro-runner`,
  `metro-connector`, `metro-server` and `metro-desktop`: 740 passed,
  2 ignored. Formatting and strict Clippy on those crates passed.
  Regressions cover interruptions before and after backup publication and
  during cleanup, a modified staged menu script, legacy MSI journals,
  cached TUF expiry, and a shared release floor raised by another checker.
  The desktop and runner update locks were also exercised in both
  directions against the published Linux scripts.
- `tests/e2e/updates.py` passed with separate test-release binaries. When
  rollback was due and the previous executable was unavailable, the runner
  saved rollback intent, exited with status 75, and sent no claim. The same
  test exercised the in-place update and the rollback after three restarts.
- Packaging, release-signature and Windows-signing suites: 286 passed,
  11 skipped. Published installer fixtures matched the signed 0.4.0
  `SHA256SUMS` entries. The Linux installers ran in throwaway homes. The
  Windows fixture exercised the published and current lock paths in
  PowerShell on Linux, stopping before extraction; it was not an MSI run.
- The admin browser suite passed 22/22 in
  `mcr.microsoft.com/playwright:v1.58.2-noble`. The release, connector and
  desktop crates checked for `x86_64-pc-windows-gnu`, with pre-existing
  connector warnings. This was cross-compilation only.

Native Windows MSI transactions, helper death and shortcuts, live TUF
refresh, and updates between published Metro releases were not tested.

## Source only: updater review 2 (2026-11-25, local)

Tested on `lane/updates-backend` at `3de67c1`. This work was not part of
Metro 0.4.0 and was not published or merged.

- The locked Rust workspace suite ran with `METRO_SERVER_BIN` pointed at
  the local server binary: 803 passed, 2 ignored. Formatting and workspace
  Clippy (`--all-targets --all-features -- -D warnings`) passed.
- Locked all-features tests for `metro-release`, `metro-server`,
  `metro-runner`, `metro-connector`, and `metro-desktop`: 730 passed,
  2 ignored. This run omitted debug symbols to fit on disk.
- The eight plain end-to-end scripts passed against builds without
  test-release hooks: `smoke`, `threads`, `device_connector`, `settings`,
  `schedules`, `intelligence`, `attachments`, and `library`.
- `tests/e2e/updates.py` passed with separate test-release fixture
  binaries. It verified the update notice and owner-only request, updated
  the runner from 1.0.0 to 1.0.1 without restarting the process, then
  rolled a crashing 1.0.2 back after three restarts and reported
  `start_failed`.
- A build check with the `e2e` feature and `METRO_RELEASE_CHANNEL=release`
  was rejected by the compile-time guard as expected.
- The packaging, release-signature, and Windows-signing suites ran with
  PyYAML 6.0.4: 282 passed, 11 skipped. The PowerShell fixtures ran on Linux;
  they are not native Windows install or signing tests.
  Both Linux installers failed the new live-lock regressions when the same
  tests were run against the scripts from `b04dd43`.
- The admin browser suite passed 22/22 in
  `mcr.microsoft.com/playwright:v1.58.2-noble`. `actionlint` 1.7.12 passed.
- `metro-release`, `metro-connector`, and `metro-desktop` checked for
  `x86_64-pc-windows-gnu` in `metro-package-builder:windows-gnu`. This was
  a cross-check only. Native Windows MSI execution, shortcuts, and helper
  handoff were not exercised.

The trust tests replay CDN-captured signed TUF metadata locally and verify
real Metro 0.4.0 Sigstore fixtures offline. They do not demonstrate a live
TUF refresh or an update from one published Metro release to another.

## Staged: Spaces with several agents, per-connection model lists and the desktop redesign at 4175475 (2026-11-25, project manager, local)

A **gate on unreleased source**, run on Linux and reported by the project
manager. It isn't a release, and nothing was built for distribution or
published. Its source came after the published
[Metro 0.3.2](#published-metro-032-2026-11-24-github-release-v032) release
(tag on `d943797`). It isn't in 0.3.0, 0.3.1 or 0.3.2; it was later
released in [Metro 0.4.0](#published-metro-040-2026-11-25-github-release-v040).
Packaging tests weren't rerun.

**Source.** Commits `4d72b28` through `4175475`:

- **ChatGPT connector** (`4d72b28`, `80b82cf`): reads JSON and untyped `200`
  answers, skips unknown items, reports an answer it can't use as
  `chatgpt_unusable_response`, sends the `media_type`, passes reasoning
  summaries through, sends the catalog's display names, and forwards custom
  thinking for OpenAI-compatible endpoints.
- **Per-connection model lists** (`85b579e`): listed models are opt-out,
  manual models carry owner-set thinking options, the first connection of a
  capability with a model becomes its default automatically, and the
  operator's model is shown only as described in [settings.md](settings.md).
- **Spaces** (`e0f9124`): edit, delete and leave; several agents per Space
  with `@handle` mentions; the classifier picks an agent or none; per-Space
  preferences; `reasoning_summary` events.
- **Desktop** (`5abdb06` through `4175475`): Model providers by capability
  with a details view and one grouped model picker, Space settings (General,
  agents, your preferences), the Ask-agent chooser and each run's agent,
  the activity block, the sidebar rail and resizable panels, one header
  height, per-place drafts, and **Test runner** for every member in Space
  settings › Members and runner.

| Check | Result |
| --- | --- |
| `cargo build --workspace --locked`, then `cargo test --workspace --locked --no-fail-fast`, at `8dc3f16` (no Rust changes after it) | **686 passed, 0 failed**. The Docker sandbox suite isn't claimed: those tests ran or skipped as the environment allowed. |
| e2e scripts at `8dc3f16` | 8/8 passed: smoke, threads, settings, device_connector, intelligence, attachments (`--timeout 60`), schedules (`--timeout 150`), library. `library_reference.py` wasn't run (it needs the media service's Python environment). |
| Desktop at `4175475`, NSH 0.6.1: `nsh check` | Clean |
| Desktop at `4175475`, NSH 0.6.1: `nsh test` | **400/400** |

The desktop screenshots reviewed for this gate were rendered against the
in-memory fake server. They're UI previews, not a run against a real
server, and they aren't stored in the repository.

**Not covered by this gate:**

- The connector fix with a real ChatGPT or OpenAI account: it needs a
  confirmation on the user's own device.
- Native Windows and macOS.
- Real agent picture images.
- Resetting a panel's width with a double-click.
- Packaging tests, release archives, and the Docker sandbox suite.

## Published: Metro 0.3.2 (2026-11-24, GitHub release v0.3.2)

**What was published.** The GitHub release
[Metro 0.3.2](https://github.com/wnzn/metro/releases/tag/v0.3.2), tag
`v0.3.2`, public (not a draft, not a prerelease, marked latest), published
2026-11-24T15:30:55Z by `github-actions[bot]`. The tag points at commit
`d943797a332f42bd38ca023f63f624e205af14cf` (the merge of pull request #12,
the 0.3.2 bump on `main`). It was made by the push-to-`main` CI run
[45418420759](https://github.com/wnzn/metro/actions/runs/45418420759)
(conclusion `success`), whose jobs `release / *`,
`release / windows-distribution / seed` and `/ preview`,
`publish / authorize`, `/ tag`, `/ assets`, `/ images / guard`,
`/ images / build` (amd64, arm64), `/ images / media`,
`/ images / publish`, `/ images / sign`, `/ sign / authorize`, `/ sign / sign`
and `/ publish` all passed; `publish / windows-sign` was skipped (Windows
unsigned). `v0.3.1` is tagged on `a033e85` but has no release.

It doesn't contain anything merged after `d943797` (for example the
staged desktop redesign on `ui/providers-settings-redesign`).

**Assets** (18):

| File | Signature |
| --- | --- |
| `Metro-0.3.2-linux-x64.tar.gz` + `.sha256` | `Metro-0.3.2-linux-x64.tar.gz.sigstore.json` |
| `Metro-0.3.2-windows-x64.zip` + `.sha256` | none (no Authenticode) |
| `Metro-0.3.2-windows-x64.unsigned-preview.msi` + `.sha256` | none (no Authenticode) |
| `Metro-runner-0.3.2-linux-x64.tar.gz` + `.sha256` | `Metro-runner-0.3.2-linux-x64.tar.gz.sigstore.json` |
| `install-metro-linux.sh`, `install-metro-runner-linux.sh`, `install-metro-windows.ps1`, `metro-runner-container.sh`, `metro-runner-container.ps1` | none of their own; listed in `SHA256SUMS` |
| `IMAGES.txt` | listed in `SHA256SUMS` |
| `SHA256SUMS` | `SHA256SUMS.sigstore.json` |

**Images** (public on GHCR, from `IMAGES.txt`; no `latest` tag):

| Reference | Index digest | Platforms |
| --- | --- | --- |
| `ghcr.io/wnzn/metro-server:v0.3.2` | `sha256:3095c897e1e4659eef902cbd540ab762111a895232db7818a072929bf85112d5` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-runner:v0.3.2` | `sha256:1030ed8cf44bc145d33e1e5b03ad34653f8b62179392248acda61bc97462d324` | `linux/amd64`, `linux/arm64` |
| `ghcr.io/wnzn/metro-embeddinggemma2:v0.3.2` | `sha256:5f979be7f017f890e56673442856fa29fbb4dca223ba509446471d9b6128fa68` | `linux/amd64` (no weights) |

**How it was checked** (2026-11-25, docs lane, from a Debian 13 host; no
downloaded file was executed):

```sh
gh release view v0.3.2 --repo wnzn/metro \
  --json tagName,publishedAt,assets,targetCommitish,isDraft,isPrerelease   # 18 assets, isDraft false, isPrerelease false
gh release list --repo wnzn/metro                                          # only "Metro 0.3.2  Latest  v0.3.2"
gh api repos/wnzn/metro/git/ref/tags/v0.3.2                                # commit d943797a…
git ls-remote --tags origin                                                # v0.3.1 a033e85, v0.3.2 d943797
gh run view 45418420759 --repo wnzn/metro --json jobs                      # the jobs above, all success
# Anonymous GHCR pull token, then HEAD on /v2/wnzn/<image>/manifests/v0.3.2:
#   HTTP 200 for all three images; docker-content-digest equals IMAGES.txt
gh release download v0.3.2 --repo wnzn/metro -p … # into a fresh, empty ~/.cache dir
sha256sum -c --ignore-missing SHA256SUMS                                   # IMAGES.txt and the 3 archives + sidecars: OK
sha256sum -c <each>.sha256                                                 # the 3 archives: OK
```

- The `SHA256SUMS.sigstore.json` bundle (Sigstore bundle v0.3, one Rekor
  entry, log index 4081339195) signs a SHA-256 digest equal to
  `SHA256SUMS`'s (`b77097ca…b6d5`). Its Fulcio certificate names
  `https://github.com/wnzn/metro/.github/workflows/sign-release-assets.yml@refs/heads/main`,
  ref `refs/heads/main` and commit `d943797a…`. That was read from the
  certificate with `openssl x509`; **`cosign verify-blob` wasn't run** here
  (cosign isn't installed), so the signature itself and the Rekor
  inclusion weren't checked by this run.
- The image signatures weren't checked with `cosign verify` here either.
  `IMAGES.txt` states the release workflow verified them, and the run's
  `publish / images / sign` job passed.
- Listing the archives (no extraction run): the Linux archive holds
  `Metro`, `metro-server`, `metro-tui`, `ui/Metro`, `install-desktop` and
  `RELEASE.json`; the Windows ZIP holds `Metro.exe`, `metro-server.exe`,
  `metro-tui.exe`, `ui/Metro.exe` and `RELEASE.json`; the runner archive
  holds `metro-runner`, `run-runner`, `START.txt`, `RELEASE.json` and its
  licence notices.
- `gh api /users/wnzn/packages` needs the `read:packages` scope, which this
  host's token lacks; the images were checked through the registry API
  instead.

**Windows in the release run.** `release / windows-distribution / preview`
ran on GitHub's `windows-2025` runner: it assembled and verified the
preview, installed the unsigned MSI into a chosen folder, checked the
payload, ran the server and uninstalled it, checked that the legacy script
refuses to install next to the MSI, and ran the MSI lane's native tests
(fixtures, upgrade, repair, downgrade, uninstall). All unattended.

**Not verified:** the desktop app or the MSI wizard on screen on native
Windows, by a person; any start of the released binaries or images (not
run here); `cosign` verification of the file or image signatures by
anyone outside the release workflow; macOS (not built); real vendor
accounts and sign-ins; pretrained `google/embeddinggemma-2` ranking.
Windows files carry no Authenticode signature.

## Source only: image load on Docker's classic image store, version 0.3.2 (2026-11-24, packaging lane, local)

The 0.3.1 release run failed in `release-images.yml`, job `build`, step
"Load exactly those archives": `docker load -i <name>-<arch>.oci.tar` exited
1. The orchestrator reproduced it against `docker:28.0.4-dind` (the Docker
version of GitHub's ubuntu-24.04 runners, classic overlay2 image store):
`open /var/lib/docker/tmp/docker-import-…/blobs/json: no such file or
directory`. The archives are pure OCI layouts from buildx, without a Docker
`manifest.json`, which the classic store needs and the containerd store
(Docker 29) doesn't.

Fix, in `packaging/image_release.py` `load` only: it writes a temporary
copy of the archive (in a private temporary directory that's removed
afterwards) with an added Docker `manifest.json` whose `Config` and
`Layers` (in manifest order) are the blobs of the same manifest `describe`
resolves through `index.json`, and loads that copy. `index.json` stays in
the copy, so the containerd store still loads by manifest digest. The
built archive, its digests and what `push` publishes don't change. An
archive that already has a `manifest.json` is accepted only if it names
exactly that image. The checks after loading are unchanged (exactly one
image id, equal to the config or manifest digest, then tag and platform),
and a failed `docker load` now reports Docker's error output. The version
moves to `0.3.2` (Cargo workspace, `apps/desktop/nsh.json`, `Cargo.lock`,
the file names in `docs/deploy.md` and `docs/runner.md`), because `v0.3.1`
is already tagged.

Ran locally on Debian 13 (Python 3.13, PyYAML in a throwaway uv
environment; no PowerShell, so its tests skipped). No Docker daemon was
used; `docker` is mocked in the new tests:

| Check | Result |
| --- | --- |
| `python3 -I packaging/release_policy.py version` | `version=0.3.2` |
| `cargo metadata --locked --format-version 1` | passed |
| `python3 -B -m unittest discover -s packaging -v` | 226 tests, 15 skipped, passed in a throwaway clone with the change committed; in the uncommitted worktree, one test fails only because `HEAD` is still 0.3.1 |
| New `LoadTests` (5): `manifest.json` paths and layer order, plain and index-wrapped layouts, source archive unchanged and temporary copy removed, classic and containerd ids, Docker's error shown, wrong id or platform refused, a disagreeing `manifest.json` refused before `docker` runs | passed |

**Not yet shown here:** a real `docker load` of a buildx archive on Docker
28.0.4 (classic store) or Docker 29 (containerd store) with this change,
and the release run on GitHub.

## Source only: releases ship Windows unsigned, version 0.3.1 (2026-11-24, packaging lane, local)

The maintainer reported that the 0.3.0 bump's run on `main` (GitHub Actions
run 45372491546) passed its build and test gates and then stopped in
`publish / windows-sign / guard` with `METRO_WINDOWS_SIGNING_BACKEND must be
azure or kms`: the repository has no Windows code-signing certificate, no
`windows-release-signing` environment and no signing variables. Nothing was
tagged or published. That run wasn't repeated here.

Decision: release with Windows unsigned, labelled so, until a certificate
exists. The new checked-in switch `packaging/windows-release-signing.txt`
says `unsigned`. In that mode `windows-distribution.yml` checks the seed in
official mode, then builds and natively tests the unsigned build as for a
test build, and `release-publish.yml` skips `windows-sign.yml`. The release
ships `Metro-0.3.1-windows-x64.zip`
(`RELEASE.json` `unsigned-preview`, with its commit),
`Metro-0.3.1-windows-x64.unsigned-preview.msi`, their `.sha256` files and
the unsigned `.ps1` scripts. Its release notes say the Windows files aren't
code-signed and how to check them. The version moves to `0.3.1` (Cargo
workspace, `apps/desktop/nsh.json`, `Cargo.lock`), because 0.3.0's bump
push has already happened.

Ran locally on Debian 13 (Python 3.13, PyYAML 6.0.4 and ShellCheck 0.11.0 in
a throwaway virtualenv; no PowerShell, so its tests skipped):

| Check | Result |
| --- | --- |
| `python3 -I packaging/release_policy.py version` | `version=0.3.1` |
| `python3 -I packaging/release_policy.py windows-signing` | `windows_signing=unsigned` |
| `cargo metadata --locked --format-version 1` | passed |
| `shellcheck -s sh packaging/*.sh` | passed |
| actionlint 1.7.12 (checksum as in `ci.yml`), with ShellCheck | passed |
| Every action pinned to a full SHA (the `ci.yml` check) | passed |
| `python3 -B -m unittest discover -s packaging -v` | 220 tests, 15 skipped, passed in a throwaway clone with the change committed; in the uncommitted worktree, one test fails only because `HEAD` is still 0.3.0 |
| `python3 -B -m unittest discover -s packaging/release-signatures -v` | 18 tests, 1 skipped, passed |
| `python3 -B -m unittest discover -s packaging/windows-signing -v` | 41 tests, 6 skipped, passed |

The unsigned (`--preview`) MSI's wording now fits both its uses, test
builds and unsigned releases. Its product name is "Metro (unsigned)", not
"Metro (unsigned preview)". Its first page says: "This Metro build isn't
code-signed, so Windows may warn about an unknown publisher. Before you
install it, check the file against its SHA-256 checksum (SHA256SUMS)." It
no longer says it "is not a Metro release". With the pinned MSI toolchain
(`build_msi.py fetch-tools`, hashes from `wixl-lock.json`),
`METRO_MSI_TOOLS=… python3 -B -m unittest test_windows_msi` ran 26 tests,
with 2 skipped for lack of PowerShell, and passed. That includes the real
`--preview` builds and their inspection. A `--preview` MSI built from the
lane's fake payload showed, through `msiinfo`, `ProductName` "Metro
(unsigned)", the new `PreviewNote` text, the new Comments, and no
"not a Metro release" or "local preview" anywhere in its `Control` table.
`MsiHarness.ps1` and `test-msi-harness.ps1` expect the new name, but
without `pwsh` they weren't run here.

**Not yet shown:** nothing ran on GitHub. The unsigned release path, the
native Windows checks in it (including the PowerShell harness's product-name
check), the wizard on screen, and the publication of 0.3.1 run only when the
bump reaches `main`.

## Source only: the release version moves to 0.3.0 (2026-11-24, packaging lane, local)

A protected `main` push releases only when it changes the checked-in version,
and the version has been `0.2.0` since `89eedf7` (2026-11-22). Every `main`
push since releases were retargeted to `main` therefore decided
`unchanged (before: 0.2.0, now: 0.2.0); CI only, no release` — as run 45361682056
logged — so `release` and `publish` skipped and nothing was ever published.

This bumps the version that the next release will carry: Cargo
`[workspace.package] version`, `apps/desktop/nsh.json` (which must match) and
`Cargo.lock` move to `0.3.0` together, and the three named release-file targets
in [deploy.md](deploy.md#release-files-and-images),
[runner.md](runner.md#separate-remote-runner) and the desktop README's download
names move with them. `0.3.0` rather than another `0.2.x`: `0.2.0` was never
published, and the source is well past it. Provenance prose — the 0.2.0
candidate, the current source after 0.2.0 — is left as written, because those
records still describe exactly what was verified.

**Not yet shown:** no release, file or image exists, and no official run has
been attempted. Merging a version bump into `main` starts the first attempt,
and it publishes nothing until the `windows-release-signing` environment exists
with its one `main` branch rule and `METRO_WINDOWS_SIGNING_BACKEND` and
`METRO_WINDOWS_PUBLISHER_CN` are set, because `windows-sign` runs before
`release_policy.py tag`. A bump to a prerelease such as `0.3.0-rc.1` would
publish as a prerelease instead of `latest`.

Checked locally, `python3 -m unittest discover -s packaging` with PyYAML
installed: 209 tests pass (15 skipped: no PowerShell 7, `METRO_MSI_TOOLS`
unset). `cargo metadata --locked` confirms `Cargo.lock` matches the manifests.

## Source only: CI runs only the segments a change needs (2026-11-24, CI lane, local)

Uncommitted changes on `ci/path-segmentation`, on top of `17b6e3c`, to
`ci.yml` and `packaging/package_smoke_policy.py`, renamed to
`packaging/ci_changes.py` ([deploy.md](deploy.md#ci-and-publishing)):

- The `workflows` job classifies pull requests into `main` (from the merge
  base) and now also pushes to `main` (from `github.event.before`) into five
  segments: `rust`, `desktop`, `containers`, `packaging` and `previews`
  (`package-smoke`). Each of those jobs runs only when its segment isn't
  `false`; an empty answer runs it.
- Documentation, `apps/desktop/dev`, `ops/`, `.gitignore` and
  `.env.example` need no segment. `ci.yml`, `.gitattributes`, `Cargo.toml`,
  `apps/desktop/nsh.json` and unknown paths need all of them. So does a
  push that is forced, deletes the branch, creates it, or whose `before`
  isn't an ancestor, and any empty or unreadable diff.
- `rust`, `containers`, `packaging` and `desktop` also run whenever
  `release-policy` decides to release, so they now also wait for it. The
  `release` job requires each of its gates' result to be `success`.

**Not yet shown:** any GitHub run of these changes. That a skipped job
satisfies the required checks was seen on PR #6 only for pull requests.

Checked locally, with `TMPDIR` off `/tmp`:

```sh
~/.cache/actionlint-1.7.12/actionlint -color   # clean, also with shellcheck enabled
# ci.yml's "Every action is pinned" grep       # no unpinned actions
shellcheck -s sh packaging/*.sh                # clean (koalaman/shellcheck:stable)
python -B -m unittest discover -s packaging    # 209 tests, OK (15 skipped: no pwsh, MSI tools or macOS runtimes, macOS jobs off)
python -B -m unittest discover -s packaging/release-signatures  # 17 tests, OK (1 skipped)
python -B -m unittest discover -s packaging/windows-signing     # 39 tests, OK (6 skipped)
python -B -m unittest discover -s ops/github-runner             # 33 tests, OK
```

The classifier was also run by hand as a push to `main` (`before` = first
parent) on this repository's history:

| Commit | Changes | rust | desktop | containers | packaging | previews |
| --- | --- | --- | --- | --- | --- | --- |
| `17b6e3c` | README, screenshots, docs, `apps/desktop/dev` | skip | skip | skip | skip | skip |
| `eea7221` | `ci.yml`, `release.yml`, desktop tests | run | run | run | run | run |
| `0a84b10` | `crates/connector` tests | run | skip | run | skip | run |
| `7194081` | `AGENTS.md`, `docs/acceptance.md` | skip | skip | skip | skip | skip |
| `c838263` | `packaging`, `release.yml` | skip | skip | skip | run | run |
| `7452f6f` | `ops/github-runner` | skip | skip | skip | skip | skip |

`17b6e3c` with an all-zero `before`, or marked forced, ran everything. The
`17b6e3c` push was also classified in a fresh depth-1 clone of
`github.com/wnzn/metro`, as CI checks it out; the classifier fetched
`before` and gave the same answer.

## Screenshots refreshed from main `eea7221` (2026-11-24, docs lane, local)

Uncommitted changes on `docs/readme-refresh`, on top of `eea7221` (then
`origin/main`). The desktop screenshots in `docs/screenshots/` were retaken
from that source, natively on NSH 0.6.1's Linux (GTK 4) host under Xvfb in
the `metro-desktop-shots:trixie` and `:trixie-media` images, against
debug `metro-server` and `metro-runner` built with `cargo build --locked`
at `eea7221`, on loopback, in the default dark theme. Every model was a
local double: `scripted_model.py` for chat, and keyless loopback fixtures
for System One, embeddings and media embeddings. No real vendor was called.

| Script | Files written to `docs/screenshots/` | Result |
| --- | --- | --- |
| `apps/desktop/dev/screenshots/capture.sh` (all scenarios) | `connection`, `connection-error`, `room-runner`, `space-members`, `agent-thinking`, `agent-activity-expanded`, `chat-runs`, `thread`, `settings-runners`, `settings-providers`, `settings-device-onboarding`, `settings-appearance`, `settings-space-runner` | pass; the compact profile save was checked on the server |
| `capture-routing.sh` | `model-routing`, `model-routing-dataflow`, `model-sharing`, `route-attribution` | pass, after the fixes below |
| `capture-library.sh` | `library-assets`, `library-search`, `library-open-page`, `library-open-image`, `library-revocation-before`, `library-revocation-after` | pass, after the fixes below |
| `capture-discovery.sh` (new) | `semantic-search`, `scheduled-tasks` | pass; System One was called, and the one-time task dispatched |

That's 25 regenerated files, with the same names. Each script's own check
found none of its tokens or keys in the output, the checkout or the staged
app. Every new image was also reviewed by eye against the old one: no token
on screen (the device token is masked), no error banner except the intended
`401` in `connection-error`, and a fully drawn window. They were then
optimized with `optipng -o5 -strip all`. ImageMagick `compare` found them
pixel-identical before and after.

Two referenced files were **kept unchanged**: `local-workspace-relaunch.png`
and `settings-profile.png`. They're the 0.2.0 Linux-candidate QA shots of a
packaged archive across a relaunch, with the native file picker
([below](#staged-020-linux-candidate-local-workspace-and-desktop-qa-2026-11-22-project-manager-local)).
The screenshot scripts can't reproduce that flow, and these shots show the
older UI.

Script fixes, all dev tooling under `apps/desktop/dev/screenshots/`:

- `capture-routing.sh` and `capture-library.sh` use a random private X
  display per run, like `capture.sh`. With the default `:99` and
  `--network host`, two captures at once collided.
- `routing-steps.mjs`:
  - opens a connection's **Manage** before its sharing control;
  - waits for the route badge *Routed: Incident review*;
  - scrolls the Settings window to the use cases, and to the whole sharing
    warning.
- `library-steps.mjs` and `capture-library.sh` follow the current layout:
  - the Library in the sidebar;
  - the media model saved in Settings › Model providers (session
    `alice-model`);
  - Index from each row's **More** menu (session `alice-index`, which also
    takes `library-assets.png`, because index status lives only in that
    session);
  - search from the box at the top, in Search › Documents & media.
- The unpublished `library-open-time.png` was dropped. In the container,
  the player refuses to play because its preview folder isn't private
  (mode 755). That's the app's own check, not a script fault.
- New: `capture-discovery.sh`, `discovery-steps.mjs` and
  `search_fixture.py`, a keyless word-overlap embeddings and System One
  double. It isn't a semantic model. It follows the same rules as
  `capture.sh`: a staged read-only app copy, tokens only in mode-600 files,
  and redacted output.

Older entries in this file that link these file names, such as the routing,
Documents & media, search, scheduled-tasks and settings captures, now show
the current UI rather than what those runs saw. Their text still describes
those runs. In particular, `model-routing.png` now shows the use cases
rather than the classifier and the routing switch, `library-search.png` is
in similarity order (not reranked), and `semantic-search.png` no longer has
per-result score labels.

Not checked here: the desktop `nsh test` suite and the Rust gate (no
application source changed), the light theme, Windows and macOS, and real
vendors.

## Source only: leaner pull request CI (2026-11-24, CI lane, local)

Uncommitted changes on `ci/trim-steps`, on top of `3933776`, to `ci.yml`,
`release.yml` and `packaging/package_smoke_policy.py`
([deploy.md](deploy.md#ci-and-publishing)):

- The `workflows` job's policy step reads one diff of a pull request into
  `main` and gives three answers: `skip_previews` (as before),
  `docs_only` and `containers`. Pushes, other bases, empty or unreadable
  diffs, symlinks and unknown paths answer `skip_previews=false`,
  `docs_only=false`, `containers=true`.
- `docs_only=true` skips `rust`, `containers` and `desktop`. Documentation
  means Markdown and images under `docs/`, top-level Markdown and Markdown
  under `ops/`, and nothing else.
- `containers=false` skips `containers`. Its inputs are the Dockerfile,
  `.dockerignore`, `.gitattributes`, the Cargo files, `crates/`, the
  Compose files, `services/`, the two container runner scripts,
  `tests/e2e/`, `rust-toolchain*` and `ci.yml`. Only paths under `docs/`,
  `apps/`, `examples/`, `ops/`, other `packaging/` and `tests/` files,
  other `.github/` files, `.cargo/`, top-level Markdown, `.env.example`
  and `.gitignore` can skip it.
- `rust` and `containers` now wait for `workflows`, and always run on
  pushes, including when `workflows` fails.
- The `desktop` job no longer runs `nsh build --release`; it keeps
  `nsh check` and `nsh test`.
- `release.yml`'s `desktop-linux` no longer has the best-effort Xvfb
  launch (`continue-on-error`) or its screenshot upload.

**Not yet shown:** any GitHub run of these changes. That a job skipped by
`if:` satisfies the required `rust` and `containers` checks, and the job
conditions themselves, were checked only by the contract tests below, not
on GitHub.

Checked locally, with `TMPDIR` off `/tmp`:

```sh
~/.cache/actionlint-1.7.12/actionlint -color   # clean
# ci.yml's "Every action is pinned" grep       # no unpinned actions
python -B -m unittest discover -s packaging    # 200 tests, OK (15 skipped: no pwsh, MSI tools or macOS runtimes, macOS jobs off)
python -B -m unittest discover -s packaging/release-signatures  # 17 tests, OK (1 skipped)
python -B -m unittest discover -s packaging/windows-signing     # 39 tests, OK (6 skipped)
python3 -B -m unittest discover -s ops/github-runner            # 33 tests, OK
```

The policy was also run by hand on this repository's history, as a pull
request into `main` from each commit's parent:

| Commit | Changes | skip_previews | docs_only | containers |
| --- | --- | --- | --- | --- |
| `ff787b7` | `docs/acceptance.md` | true | true | false |
| `1719366` | `tests/e2e/schedules.py` | true | false | true |
| `0a84b10` | `crates/connector` tests | false | false | true |
| `057284a` | `apps/desktop` and docs | false | false | false |
| `82ff919` | `compose.prebuilt.yaml`, a packaging test | false | false | true |

`ff787b7` as a push or as a pull request into `master`, and an invalid SHA,
answer `false`, `false`, `true`. In a throwaway clone, one-file commits on
`3933776` gave: `Dockerfile` false, false, true; `.github/workflows/release.yml`
false, false, false; `docs/screenshots/new.png` true, true, false.

**Desktop tests and the wall clock (`ad8f994`).** Three schedule-card
tests compared fixed November 2026 firings with the app's `Date.now()`
and broke as the real date moved on. They now run on NSH's manual clock
from Mon, Nov 23, 2026 12:00 UTC. Desktop `nsh test`: 353/353, and
`nsh check` passed (NSH 0.6.1).

**`desktop-linux` installer check without a download.** The installer
step's real `--install-deps` run downloaded about 58.5 MB from GitHub's
Ubuntu mirror. That took 10–16 minutes, and in run 45320397101 more than
57 minutes before the run was cancelled. A cache of the `.deb` files was
tried (`2decebd`) and removed again: only a `main` run that suffered the
same download could fill it, and it added five steps. The step now needs no
network:

- Where `ldd` finds libraries missing, it checks that the installer
  without `--install-deps` refuses, prints the exact
  `sudo apt-get install --no-install-recommends libgtk-4-1 libwebkitgtk-6.0-4 gstreamer1.0-plugins-base`
  line and installs nothing.
- Where the libraries are already present, it runs the real install,
  `check-deps`, both updates and the uninstall.

`--install-deps` itself, and install, update and uninstall without the
libraries, are covered by `packaging/test_installers.py` with fake tools.
`desktop-linux`, `desktop-windows` and `runner-linux` now have job
timeouts of 30, 40 and 20 minutes. Recent runs took about 5–7, 7–15 and
4 minutes. Checked locally:

```sh
~/.cache/actionlint-1.7.12/actionlint -color   # clean, also with shellcheck (koalaman/shellcheck:stable)
# ci.yml's "Every action is pinned" grep       # no unpinned actions
python -B -m unittest discover -s packaging    # 202 tests, OK (15 skipped, as above)
python -B -m unittest discover -s packaging/release-signatures  # OK (1 skipped)
python -B -m unittest discover -s packaging/windows-signing     # OK (6 skipped)
python3 -B -m unittest discover -s ops/github-runner            # 33 tests, OK
```

**Not yet shown:** this step on GitHub.

## Source only: releases from `main` on a version bump (2026-11-24, CI lane, local)

Uncommitted changes on `fix/ci-cleanup`, on top of `106e5da`
([deploy.md](deploy.md#releases-from-main-on-a-version-bump)).
`main` is the only long-lived branch. Earlier entries that name `master`
describe the source as it was then.

- Every release guard, signer identity and provenance check now names
  `refs/heads/main` and `ci.yml@refs/heads/main`: `release_policy.py`,
  `winsign.py`, `release_signatures.py`, `ci.yml`, `release.yml`,
  `release-publish.yml`, `windows-sign.yml`, `windows-distribution.yml`,
  `sign-release-assets.yml` and `release-images.yml`. `ci.yml` no longer
  runs on `master` pushes.
- Only a version bump releases. `release_policy.py decide` compares the
  checked-in version with the one at `github.event.before`. Without a
  change, or without a readable previous version, it answers
  `release=false` before any GitHub call. `authorize` and `tag` recheck the
  bump and fail without one.
- A version bump uses the earlier eligibility table. A re-run of the bump's
  run resumes after a failure.
- Release runs keep the `desktop` job on GitHub-hosted runners. The
  self-hosted queue is used only when release-policy didn't choose a
  release.
- Every push to `main` has its own workflow-level concurrency group and is
  never cancelled or replaced; pull requests keep `ci-pr-<n>` with cancel.
  Only the `publish` job is serialized (`metro-official-release`, never
  cancelled), so only a second release run can wait behind a first.
- The Windows verifier self-test no longer decides by branch. It runs only
  when the preview job sets `METRO_WINDOWS_SELF_TEST=preview` (from
  `!inputs.release`), and refuses tags and jobs that can request an OIDC
  token.
- The `packaging` CI job also runs the `packaging/release-signatures` and
  `packaging/windows-signing` suites.
- No macOS builds for now, for Apple silicon or Intel, in previews or
  releases: GitHub's macOS runners queued for 15+ minutes and jobs were
  cancelled. `desktop-macos`, meta's macOS matrix and `macos-sign` are
  removed, along with the five Apple secrets passed to `release-publish.yml`.
  `release-publish.yml`'s `assets` job now checks the tag step's `proceed`
  itself; before, `macos-sign` did. The official set is Windows and Linux
  only (no macOS archive, no `install-metro-macos.sh`). The macOS packaging
  code and its unit tests stay. The install-step tests skip while
  `desktop-macos` is absent, and the release-assets macOS gate is still
  tested with the targets patched back in.

With version 0.2.0 checked in and nothing published, merging this releases
nothing until a later pull request changes the version.

**Not yet shown:** any GitHub run. The `windows-release-signing`
environment's deployment rule must name `main` before Windows signing can
pass. The runner routing, the `publish` concurrency group and the release
DAG without macOS were checked only by actionlint and the contract tests
below. The self-test guard ran under Linux pwsh 7.7.0 only, not on Windows.

Checked locally, with `TMPDIR` off `/tmp`:

```sh
~/.cache/actionlint-1.7.12/actionlint -color   # clean
# ci.yml's "Every action is pinned" grep       # no unpinned actions
python -B -m unittest discover -s packaging -v # 190 tests, OK (15 skipped: no pwsh, MSI tools, macOS runtimes; 3 desktop-macos step tests)
python3 -B -m unittest discover -s packaging/release-signatures  # 17 tests, OK (1 skipped: no METRO_TEST_COSIGN)
python3 -B -m unittest discover -s packaging/windows-signing     # 39 tests, OK (6 skipped: no pwsh)
python3 -B -m unittest discover -s ops/github-runner             # 33 tests, OK
# Again with pwsh 7.7.0 on PATH, as on ubuntu-24.04:
#   packaging 190 OK (10 skipped: MSI tools, macOS runtimes, desktop-macos step); windows-signing 39 OK (0 skipped)
# shellcheck -s sh packaging/*.sh (koalaman/shellcheck:stable)  # clean
```

The policy tests run `release_policy.py` itself with synthetic GitHub
environments and no network: no-bump pushes (same version, all-zero,
unknown, malformed or missing `before`) answer `release=false`, and a bump
in a throwaway repository reaches the GitHub client. `master` refs are
refused everywhere.

## Source only: faster pull request CI (2026-11-24, CI lane, local)

Uncommitted changes on `fix/ci-cleanup`, on top of `1719366`, to `ci.yml`,
`release.yml` and `packaging/package_smoke_policy.py`
([deploy.md](deploy.md#ci-and-publishing)):

- a new push to a pull request cancels its older run; pushes and the
  official `master` group never cancel;
- the packaging tests run in their own `packaging` job, which releases need;
- a pull request into `main` skips the test builds unless it changes a
  build input; pull requests build only the Apple-silicon Mac;
- a Rust cache, written only by `main` pushes and skipped by release builds;
- the `rust` job builds its debug binaries once and no longer builds a
  release connector, and `desktop-linux` no longer runs a second release
  compile for tests.

**Not yet shown:** any GitHub run of these changes. GitHub's matrix from
`fromJSON`, cancellation and cache scoping were checked only by the
contract tests below, not on GitHub.

Checked locally, with `TMPDIR` off `/tmp`:

```sh
~/.cache/actionlint-1.7.12/actionlint -color   # clean
# ci.yml's "Every action is pinned" grep       # no unpinned actions
python -B -m unittest discover -s packaging -v # 182 tests, OK (12 skipped: no pwsh, MSI tools or macOS runtimes)
python3 -B -m unittest discover -s ops/github-runner  # 33 tests, OK
```

The `Swatinem/rust-cache` pin `d1527c8` is the commit of tag `v2.9.3`
(`git ls-remote`). The preview policy was also run by hand on this
repository's history: the `tests/e2e`-only commit `1719366` skips as a pull
request into `main` and builds as a pull request into `master` or a push; a
`crates` commit and an invalid SHA build.

## Partial: macOS installer previews on hosted Macs at b7f693b (2026-11-24, docs lane, GitHub)

Pull request #3 (`fix/macos-installer-chmod`), run
[45238024508](https://github.com/wnzn/metro/actions/runs/45238024508), at
`b7f693b`. These are **ad hoc signed previews**: not notarized, not an
official release.

- **macOS installer, Intel**
  ([job 137915858965](https://github.com/wnzn/metro/actions/runs/45238024508/job/137915858965))
  **and Apple silicon**
  ([job 137927761044](https://github.com/wnzn/metro/actions/runs/45238024508/job/137927761044),
  attempt 2): each passed install to a path with spaces, a real launch and
  clean shutdown, update and uninstall. On attempt 1 GitHub couldn't
  allocate an ARM64 runner; the retry ran the same revision.
- **Preview downloads verified:** the Apple silicon
  [artifact](https://github.com/wnzn/metro/actions/runs/45238024508/artifacts/14851224042)
  matched GitHub's digest, and its archive's SHA-256 is
  `3ebef6c2a10486686cf0c071f47aaf5cdc2e7d617f6e4bd653fb976536532072`. An
  earlier Intel artifact, from `f3bc1c8`
  ([run 45233193747](https://github.com/wnzn/metro/actions/runs/45233193747/artifacts/14848567927)),
  was verified the same way: SHA-256
  `431281f493df577e6f2a88bc87c3d88486feef42e67e938b42e1f5edebad3419`.
- **Windows** (job `137925913809`): the fixture MSI lifecycle passed,
  through repair, upgrade, refusals, uninstall and a `D:` install. It
  couldn't prove an install by a standard (non-admin) user, so this isn't
  evidence of a final Windows download.
- **Chrome and Rust** (job `137914856904`): passed.

## Partial: self-hosted CI runner stack, hosted preflight and offline image check (2026-11-23, runner CI)

The repository's own CI runner, [ops/github-runner](../ops/github-runner/README.md).
It's unrelated to Metro's Space runners.

**Not yet shown:** the runner registered to `wnzn/metro`, or any job of
`self-hosted-ci.yml` running on the operator's own machine.

**Hosted preflight passed.** Run
[45199814095](https://github.com/wnzn/metro/actions/runs/45199814095), job
`137779964816`, "Runner stack preflight" (`check-runner-stack.yml` →
`ops/github-runner/ci_preflight.py`), was a push to `main` at `7452f6f8d8d2`.
On a disposable GitHub-hosted Linux VM's own Docker, without registering
anything or using any enrollment credential, it checked:

- **Build and start:** both Compose images built, and the stack started
  with the egress proxy healthy. The jobs network is an internal, IPv6-off
  bridge in `isolated` gateway mode.
- **Containment:**
  - both containers run as non-root, with a read-only root filesystem, no
    capabilities and `no-new-privileges`;
  - no published ports, devices or host namespaces;
  - no credential-like environment variables.
- **Mounts:** the effective mounts were only the expected tmpfs and two
  plain Docker-managed local volumes (state and scratch). There were no
  host paths, volume driver options or Docker socket.
- **Network:**
  - GitHub's public Git endpoint was reachable through the proxy;
  - a `CONNECT` to another host was refused (403), and its header didn't
    appear in the logs;
  - direct TCP from the runner to a GitHub address, to a listener on the VM
    itself, and to a LAN-like listener on another bridge was blocked.
- **Tools:** the pinned NSH 0.6.1 and its offline TypeScript 7.0.2 built and
  tested a small fixture app inside the runner, as UID 1001.
- **Persistence:** the runner reported "not registered". A marker file in
  the state volume survived `down` and `up`.

**Earlier, offline, from the runner image:** Metro's desktop app passed
`nsh check`, `nsh build --release` and the focused Shell tests (13/13), with
the network disabled and an empty `HOME`. This was a local run of the
image, not a GitHub job.

## Partial: automatic releases from protected master, branding, and the first GitHub run (2026-11-23, docs lane, local and GitHub)

**No release exists.** Nothing has been signed, notarized or published for
real. The public repository `wnzn/metro` has only `main`, with no `master`
branch and no release.

**Release process in the source:**
- policy and workflow graph: `1b3edab`;
- Windows signing and GHCR: `1cb6094`;
- Sigstore: `2cfdc24`;
- MSI: `f642616` and `6171c75`.

It's described in [deploy.md](deploy.md#ci-and-publishing). Its first real
run needs a protected `master` branch, the macOS secrets and the Windows
signing setup.

**Local checks at `82ff919`** (docs lane, re-run for this record):

| Check | Result |
| --- | --- |
| `python3 -m unittest discover -s packaging` with PyYAML (`CI=1`). Covers the release policy (official master push versus tags, PRs, `main` and manual runs; eligibility states; immutable tag; staged publication with digest checks), the release set, macOS signing with stand-in Apple tools, installers and the workflow graph. | 136 pass. 9 skipped: PowerShell 7 isn't installed here, and the MSI tool tests need `METRO_MSI_TOOLS`. |
| `packaging/release-signatures` tests | 16 pass, 1 skipped |
| `packaging/windows-signing` tests | 33 pass, 1 skipped |
| actionlint 1.7.12 with shellcheck on every workflow | Clean |
| `cargo-notices.py --offline` for both macOS targets with `metro-tui` | Pass (the `block2` notice gap was removed in `1feba10`) |

**Reported by other lanes** (each at its own commit; not re-run here):

| What | Where | Result |
| --- | --- | --- |
| Desktop at the train identity commit (frozen) | `72f60c1` | 352 tests pass |
| Desktop search centering | `f94656b` | 13 focused tests pass; centering checked in the native GTK app |
| Terminal client F7 sidebar toggle, real PTY | `88a058b` | Pass |
| Admin panel | — | 21 Chromium checks and 8 Rust tests pass |
| Backend | `1feba10` | 662 tests pass, 2 ignored; 8 end-to-end scripts pass |

**Design facts these record:**
- Metro's train identity, with the lowercase `metro` wordmark.
- The desktop bundles the Inter font, with its license.
- The MSI's setup window uses Windows' Segoe UI.
- The desktop's Settings, Navigation and Runs panels collapse independently,
  with **Mod+B** and **Mod+Shift+B**.
- The terminal client's **F7** hides or shows its sidebar.

**First GitHub run: `45182697863`.** It was the first hosted run of CI. It
exposed test fixtures that didn't hold up on GitHub's runners, which
separate lanes are fixing (for example `e4f1ce2` and `15e51d8`). **Not
every hosted job has passed yet.** No run has signed, tagged, pushed an
image or published anything.

**Not verified:**
- native Windows: the MSI wizard and `msiexec` checks, and any Windows
  start-up beyond Wine;
- Apple Developer ID signing and notarization;
- Windows Authenticode signing by a real publisher;
- any real vendor account or sign-in;
- a public release, and the images on GHCR.

## Source only: terminal client at 142bc85 (2026-11-23, project manager, local)

`metro-tui` ([terminal.md](terminal.md)) is in the source at `142bc85`. It
isn't in any packaged, tested or released download, and the 57409bb setup
cut below doesn't contain it. Until a standalone build of it is verified,
this entry records only what its committed test covers.

**The committed test.** `crates/tui/tests/pty_qa.py` runs the real Linux
`metro-tui` binary in a pseudo-terminal against a real, isolated
`metro-server`, with two synthetic accounts and a scripted loopback model.
It uses no real vendor or credentials. It checks, in order:

- Opening makes no model call. Only the caller's Spaces are listed; another
  account's Space never appears.
- **F1** opens help. In personal Chat, **F3 Save note** posts with no model
  call, and **Enter** on a question asks the agent with the default model.
- A Chat draft survives moving to a room. In the room, `@bob` alone and a
  plain **F3** post call no model, and **F2** asks with the default.
- **F4** chooses another connection, and **F2** uses exactly it. After that
  connection is deleted, sending is refused with a prompt to choose again:
  the draft stays, nothing is posted, and no model is called. Choosing again
  works.
- A synthetic paired device advertises a model with thinking levels; **F4**
  picks `high`, and the relayed job carries exactly that model and level.
- A draft containing the sign-in token is refused. An escape sequence in a
  message and the tokens never appear in the terminal output.
- Resizing to 6×32 and back redraws, and Ctrl-C quits with the terminal
  restored.
- The hidden `Metro token:` prompt signs in; Ctrl-C at the prompt exits
  cleanly.
- A wrong token shows HTTP 401. A token file with mode 644 is refused
  (`chmod 600`). A redirecting server shows HTTP 302 and isn't followed.
  Proxy variables pointed at the model aren't used.

The terminal client's lane reported this test passing at `142bc85`. No run
receipt is stored with this record, and the docs lane didn't re-run it. The built binary's
`--help` output was checked against the committed source.

**Not covered:** a packaged or released `metro-tui`, native Windows or macOS
terminals, a real vendor or account, and real network conditions.

## Staged: installers and setup at 57409bb (2026-11-23, project manager, local)

A frozen local integration cut, **not a release**. Nothing was published or
signed. Later work (an MSI installer, a terminal Metro client, Authenticode,
notarization, signed manifests or images) is **not** in this cut, and this
cut contains no terminal client.

**Source.** `57409bb309ee4169c9a2dbeae9ead5c81533bbc6`, with installer
scripts as of `fb7cb06`. The backend was gated at `6392af4`, whose
`Cargo.toml`, `Cargo.lock`, `crates/` and `tests/e2e/` are identical to this
cut.

| Check | Result |
| --- | --- |
| `cargo fmt`, build, clippy | Pass |
| Rust tests | **657 passed**, 0 failed, 2 ignored on purpose |
| e2e scripts | 8/8: smoke, threads, settings, device_connector, intelligence, schedules, library, attachments |
| Desktop: `nsh check`, release build | Pass |
| Desktop `nsh test` | **351/351**, with 0 failures, errors or skips. The first full run had one isolated timeout (a QuickPreview test whose held read didn't park in time); the recheck passed in full |

**Local files** (not release files), in `dist/setup-testing/57409bb309ee/`
with `SHA256SUMS` (all nine checked OK):

| File | SHA-256 |
| --- | --- |
| `Metro-0.2.0-setup-57409bb309ee-linux-x64.tar.gz` | `3937e9dda2148f0d98dcb90f7b87e40adc9eeb62496b44e52abdabefa8ed32cc` |
| `Metro-0.2.0-setup-57409bb309ee-windows-x64.zip` (unsigned) | `fc9680aacab6679fad7903d78247f05f1481a01fe47175c727c4eef3df20771b` |
| `Metro-runner-0.2.0-setup-57409bb309ee-linux-x64.tar.gz` | `6bb85470ae2c4d4ebefd4559516761b49e275acbc77914ca057ec5d4aed64a2c` |

The six installer scripts sit beside them, each with its own checksum.

**Linux installers, in isolated containers, on Debian 13 and CachyOS:**

- `install-metro-linux.sh` and `install-metro-runner-linux.sh` both
  installed, and upgraded a distinct baseline built from the same source to
  the final archive. Both refused a wrong archive checksum.
- An opted-out runner choice survived the upgrade. A default install left
  the empty `enable-local-runner` marker. Removal kept data and
  configuration.
- The runner's `doctor` refused a token file with the wrong mode, and
  passed once that was fixed. The user service unit was written and
  removed; it wasn't started.
- **CachyOS** (a real CachyOS userland image, real offline `pacman` with a
  trusted signature policy): with WebKitGTK missing, the installer refused
  and changed no packages. With `--install-deps` it installed the resolved
  package transaction, and afterwards `ldd` found no missing libraries.
  **No GUI was run on CachyOS.**

**Native GTK on Debian 13, from the installed archive.** This ran in an
isolated read-only root with loopback-only networking, scripted model
endpoints and synthetic accounts:

- **The desktop's own runner, opted out:** no registered runner existed,
  before or after a restart.
- **The desktop's own runner, opted in** (installed with `--local-runner`):
  - **Settings › Runners** showed it online, with the same runner ID after
    a restart. Two new Spaces started unattached.
  - Attaching it to one Space left the other unattached, until it too was
    attached explicitly. Each Space's Demo and agent `workspace.read` saw
    only that Space's own files.
  - After it was detached from one Space, that Space got no new tool
    result, while the other still did.
  - A second bundled server reached from the same app got no local runner.
  - Another member couldn't attach the owner's personal runner (403 in the
    owner's Space, 404 in their own).
- **Monitoring in Settings:** the This computer, My Chat, Space and
  Organization sources were each selected natively.
  - A failed turn in one Space appeared only in that Space, not in the
    other Space or in My Chat.
  - A failed personal turn appeared only in its owner's My Chat.
  - Member and outsider reads of a Space were refused (403, 404), and
    asking for another person's personal events was rejected.
  - Both kinds of event survived a server restart.
- **Composer:**
  - **Grouping:** the grouped picker showed Default on its own, then two
    providers offering the same model ID. A connection that couldn't be used
    had nothing to pick.
  - **Personal Chat:** the first question showed **Ask agent ↵** with the
    closed model and effort, and Return sent exactly that pair.
  - **Space:** `@bob` alone called no model, and an explicit Ask used the
    Space's own choice.
- **Not covered:** sign-out and reopen, an injected device-local failure,
  screen-reader labels, a real vendor or sign-in, and any CachyOS, Windows or
  macOS GUI.

**Windows, under Wine 10 only:**

- **Launch:** the unsigned packaged launcher started its renderer window,
  and the bundled server answered health and sign-in checks (401 anonymous,
  200 for a synthetic account).
- **Not verified:** the window was blank, and Wine reported no window icon.
  `install-metro-windows.ps1` wasn't run on Windows. Native Windows
  rendering, the Windows installer, and the container scripts
  (`metro-runner-container.sh` / `.ps1`) are **not verified** by this cut.

**Optional: container images, local only.** Server and runner images for
`linux/amd64` were built from `git archive` of this commit with the
repository's Dockerfile, under local test tags:

- server manifest `sha256:97fb387d0cab39324eb63d7ec6fe89794f7ad15db0b22724a5e3115fccc8010b`
- runner manifest `sha256:7ee310575dc5fdf13133181fdf9c799a2008d245e7e7d782ea483ea20a2fa373`

One smoke on those exact digests passed:

- health check, and 401 for an anonymous caller, an unknown bearer and an
  unknown runner;
- 404 for outsiders;
- claim and result for a dedicated runner, and for a registered runner in
  two Spaces;
- non-root users, a read-only root filesystem and no published ports;
- no token in `docker inspect` or the logs.

They're **unsigned and not in GHCR**. The saved bundle hasn't been
smoked again since, arm64 wasn't covered here, and the media image wasn't
included.

**Receipts**, kept locally outside git:
- `dist/ui-review/setup/57409bb309ee/` (`backend.json`, `desktop.json`,
  `nsh.junit.xml`, `installer-qa.txt`, and the native GTK `RECEIPT.md` and
  assertions);
- `dist/docker-testing/`.

Earlier failed QA attempts are kept in those receipts; host temporary-file
exhaustion forced private isolated runtimes, and no frozen binary or
installer script was changed. The results above are the record.

## Staged: composer models and Ask from personal Chat at 28ba4e2 (2026-11-23, project manager, local)

A local test cut, **not a release**. Nothing was published, and the
[Metro 0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local)
is still the current final local result. Later commits (`797eac1` server
monitoring, `322dc9b` desktop operational errors) aren't part of this cut
and have no acceptance run recorded yet.

**Source.** `28ba4e2257612bc759b4ebff1d01ecce3a473833`. It adds, since the
`ba07516` cut below: a model and thinking-level picker for agent turns
(`004dd2b`), approved models advertised by device connections (`0c4dcfd`),
owner-fetched model lists (`82fd49e`, `67194e7`), the ChatGPT effort and
recovery fixes (`4824d8a`), packaged icons (`32a46a0`, `b8ac423`), **Ask
agent** from personal Chat with the chosen model and effort (`c836eee`),
catalog invalidation on credential changes (`2352b86`), server validation
of per-turn choices in personal Chat and Spaces (`e97c850`), and opening
provider setup when the composer has no models (`28ba4e2`).

| Check | Result |
| --- | --- |
| `cargo fmt`, clippy, build | Pass |
| Rust tests | **610 passed**, 0 failed, 2 ignored on purpose |
| e2e scripts, original and unmodified | 8/8: smoke, threads, settings, device_connector, intelligence, schedules, library, attachments |
| Desktop: `nsh check`, release build, `nsh test` | Pass; **323/323**, with 0 failures or skips |
| Packaging tests | 10/10 |

**Test archives** (local only, not release files):
`Metro-0.2.0-composer-28ba4e225761-linux-x64.tar.gz`, SHA-256
`1badb0ab278c4f2a70bf86a205fa40d50996638c36db12ac9cca6fbb1d9a9f65`, and
`Metro-0.2.0-composer-28ba4e225761-windows-x64.zip`, SHA-256
`89ef0dbfdc5821b999bbc055aa23f41fe5012252d373308e17be27971bc2c585`.
The package audit found the Windows launcher's icon group with all seven
frames (16 to 256 px), and on Linux the optional `./install-desktop
--install` wrote a menu entry with the exact launcher, icon and window
class, plus a 256×256 PNG and a scalable SVG; `--uninstall` removed them.

**Native Linux GTK, the packaged archive (Xvfb, read-only install).** The
archive's own `metro-server` ran with a fresh database and disposable
synthetic accounts. All 70 `RELEASE.json` digests matched. The chat model
was a scripted loopback `device-openai-oauth` worker that advertised two
approved model IDs; no vendor endpoint or account was used.

| What the tester did | What was checked |
| --- | --- |
| Opened **Model** in an empty personal Chat | The picker showed **Default** and the two approved models; five thinking levels for the chosen one |
| Typed a question with no mention, pressed Return | **Ask agent ↵** was the visible primary action. Exactly one model call, with the chosen model and level; the reply appeared in Chat |
| Pressed **Save note** | The note was saved; no model call |
| Attached a file through the native GTK chooser, sent with an empty message | One attachment saved; no model call |
| In a Space lobby, chose another model and `low`, sent `@bob` only | Bob was the recipient; no model call |
| Pressed **Ask agent** on an unmentioned Space question | Exactly one model call, with that Space's chosen model and level; the reply appeared in the room |

Exactly two model calls were seen over the whole run. Screenshots of the
picker, the levels, the Ask default and both replies were reviewed and
contain only synthetic content.

**Windows, under Wine 10 on Linux only.**

- The packaged launcher started its UI child, the window was titled Metro,
  and the bundled server answered health checks (`/v1/me` 401 without a
  token, 200 with a fixture token).
- The window rendered **blank** under Wine, and Wine reported no live window
  icon. Native Windows rendering, input and icons are **not verified**.
- The Windows connector's ChatGPT sign-in tests (Windows x64 executables run
  under Wine against scripted loopback services, no network): 10 passed, 0
  failed. They covered first chat, history, tool-call continuation,
  `high`/`max` effort, 16 vendor error cases with bounded messages,
  token refresh under eight concurrent callers, and plan-scope loss. No real
  account, live entitlement or effort support was tested.

**Not covered:** native Windows, macOS, a real vendor account or sign-in,
the real connector's HTTP translation in the native GUI run (covered only by
`crates/connector/tests/openai_oauth.rs`), and publishing.

**Receipts** are kept locally, outside git, under
`dist/ui-review/composer-models/28ba4e225761/` (`verification.json`,
`backend-receipt.json`, `package-audit.log`, `windows-inference.md`,
`native/RECEIPT.md`, JUnit report). The results above are the record; the
files are supporting evidence only.

## Staged: startup server, attachments and device sign-in at ba07516 (2026-11-23, project manager, local)

A local test cut, **not a release**. Nothing was published.

**Source.** `ba07516bec5c0a02bb046be9d061d64f14693e4e` (desktop), with the
server identical to `f82b606`.

| Check | Result |
| --- | --- |
| Rust tests | **596 passed**, 2 ignored on purpose |
| e2e scripts | 8/8, as above |
| Packaging tests | 8/8; startup integration checks 6/6 |
| Desktop: `nsh check`, release build, `nsh test` | Pass; **311/311**, with 0 failures or skips |

Test archives (local only): Windows
`Metro-0.2.0-dev-ba07516bec5c-windows-x64.zip`, SHA-256
`2260ba0b0e9b1b7fc5f2dcd241edba7934f0d0009eb28100c25b57cab2d0f904`; Linux
`Metro-0.2.0-dev-ba07516bec5c-linux-x64.tar.gz`, SHA-256
`a3d7923df029c3fd79c104f49d7ba6bdc00ba14bbbaecd215d43c6442d3a8be5`.

**Native Linux GTK, the packaged archive:**

- **Startup server.** Thirteen steps were each confirmed on screen: a clean
  start, adding a server, ordinary use, setting a remote server as the
  startup server, a cold start into it, a refused token, signing in, reset,
  reset to local, forgetting a server, after forgetting, signing out, and a
  stable restart. *Observation:* after a server is forgotten, its address can
  still prefill the generic connection form. It's gone from the saved list and
  the startup choice, and no request went to it.
- **Attachments** (three synthetic accounts: owner, member, outsider; real
  GTK file chooser, real file bytes):
  - Cancelling the chooser, or removing a staged file, uploaded nothing.
  - In personal Chat and in a Space room, a staged file uploaded only on
    **Send**, then opened from the transcript in the Library with the right
    badge and the exact bytes.
  - The Library listed exactly those two files. The private file returned 200
    to its owner and 404 to the others; the Space file 200 to both members
    and 404 to the outsider.
- **ChatGPT sign-in with no network** (Docker `--network none`, no vendor
  account): after consent and pairing, **Sign in with ChatGPT** showed an
  actionable error that no browser was opened and the sign-in service was
  unreachable, with **Retry ChatGPT sign-in**. Retry returned the same error.
  No link or token appeared. Minor copy issue: the banner repeats that no
  browser opened. Waiting, cancel and a successful sign-in weren't
  exercised.

**Windows, under Wine 10 only:** fixture sign-in retry flows (25 completed)
and concurrent credential writes (50 successes). Native Windows and a live
vendor sign-in are **not verified**.

**Receipts** are kept locally, outside git, under
`dist/ui-review/ux-round2/ba07516bec5c/`.

## Staged: Windows test build at 5035545 (2026-11-23, project manager, local)

A local, unreleased Windows x64 test build, for handing off to Windows
testing. It isn't the 0.2.0 release or a replacement for it, and nothing
was published.

- **Source:** `5035545809ab7fb4edfb7444ca12e3c8c02ae949`, with the UI as of
  `8fcc32f`.
- **Build:** the Windows UI from the official, pinned NSH 0.6.1. The
  launcher and server were cross-built locally for Windows GNU x64.
- **File:** `Metro-0.2.0-dev-5035545-windows-x64.zip`, SHA-256
  `1317054d81c9cec245f58ca8445969554e425a93c16eac40c1c6c8be339625c2`, in
  `dist/windows-testing/` (local, not in git).
- **Checked:**
  - All 66 hashes in `RELEASE.json` matched.
  - The archive's integrity was checked.
  - All three executables are PE32+ x64.
- **Under Wine:**
  - The launcher started the renderer and opened a window.
  - The server's health check and test sign-in worked.
  - The window was blank, so real Windows rendering, sign-in and **Use
    locally** are **not** verified.
- **Packager fix `0467371`:** it lists the four production icon modules
  explicitly. 8/8 packaging tests passed, and the ZIP it emitted was
  byte-identical.

## Staged: quick search as you type (2026-11-23, project manager, local)

Local and unreleased: nothing was packaged or published. It doesn't change
the [UI gate below](#staged-desktop-ui-gate-after-020-2026-11-23-project-manager-local)
or the 0.2.0 local release.

**Source.** App `95a3d2b9064a18818681b2a6bf55d932a52b6679`. Server `d6513c6`.

| Check | Result |
| --- | --- |
| Desktop, from a clean archive of `95a3d2b`: NSH 0.6.1 `nsh check`, `nsh build --release` and `nsh test` | Check and build passed. Tests: **272/272**, with 0 failures, errors or skips. JUnit report `verified-95a3d2b90.junit.xml` |
| Follow-up `05fbfb6` (test only) | 17/17 targeted tests |
| `cargo test --locked -p metro-server` at `d6513c6`, 19 nonempty test binaries | **342/342** |

**Native Linux GTK, dark and light, at 1200×1000 and a compact 1200×560.**
Chat, System One, embeddings and media connections were all configured.

- **No model while typing:**
  - Typing made zero model requests. The app sent only
    `POST /v1/search/quick`, and authenticated reads of the preview bytes.
  - The only model calls came from the full search, after **More results**.
- **Previews:**
  - A text file showed an excerpt, and a PNG showed the image itself.
  - A WAV showed its real waveform and duration.
  - Video first frames were checked against the frame's own pixels: VP8
    WebM, and H.264 MP4 on a host with the H.264 codec.
  - Without that codec, H.264 MP4 showed its fallback message instead.
  - An unindexed Markdown file was found by its name.
- **Keyboard and pointer:**
  - In the 560 px window, the arrow keys scrolled all the way down to **More
    results**.
  - Return opened the selected row, or full Search from More.
  - Ctrl+K focused the box. Escape closed the list and kept the query.
  - Clicking a file row opened it. Clicking More opened full Search.
- **Scope and access:**
  - The Library's **Show files from** scope carried into quick results and
    More.
  - Only current memberships were searched. Bob's private file never
    appeared.
- **Not a blocker:** after a file is opened, the top box shows the
  Library's own search field. The quick query isn't carried over.

**Automated tests only:**

- MP3 title and artist tags, shown with no waveform.
- Bounded DOCX text, shown where it can be read.
- The PDF fallback.

**Not verified:**

- Windows and macOS.
- Video on a host without the codec, beyond its fallback.
- General audio or video playback and seeking.

**Receipt:** stored outside the gallery.

- `~/.cache/metro-release/quick-search/final-95a3d2b/RESULTS.txt`, with 32
  delivered PNGs listed in `deliver/SHA256SUMS`.
- The app and server gate logs are in the sibling `checks/` directory.

**Follow-up: compact result rows, `70587cb`.** This followed feedback that
the rows had too much text and nothing to tell them apart. The results
above are for `95a3d2b`. At `70587cb`, the project manager checked the
following natively in NSH/GTK:

- **1200×1000, both themes, the same `mixer` query:**
  - All six file rows fit together. At `95a3d2b`, four were fully visible.
  - Each row has one line under its name and an extension badge, instead
    of repeating the location.
  - Files and messages are listed separately.
- **780×560:** Down reached **More results** in the footer, and Return
  opened full Search.
- **Model calls:** both typing runs with mixed results made zero model
  requests.
- **Tests:** `nsh check` passed. QuickSearch 19/19, QuickPreview 5/5 and the
  preview-data tests 11/11.
- **Evidence:**
  - `dist/ui-review/quick-search/rows/` (`before-after-dark.png`,
    `before-after-light.png`, `compact-more.png`);
  - `~/.cache/metro-release/quick-search/row-review/70587cb9b0bf/`.
- Only the targeted tests above are recorded for `70587cb`. It isn't a
  release, and nothing was packaged.

**Follow-up: extension badges, `8fcc32f`** (after `031d20c`; a visual
change only). Extension badges now use semantic colors, and the rows have
even gutters. The project manager checked this natively in dark and light
at 1200×1000, and **More results** could still be reached from the
keyboard at 780×560. At 720×560 a long `.MARKDOWN` badge stayed whole on
one line, next to a shortened title. The eight new badge text/fill pairs
per theme measured at least 5.60:1 in light and 9.78:1 in dark. `nsh
check` and the release build passed, and QuickSearch passed 20/20.
Evidence: `dist/ui-review/quick-search/extensions/` (`dark.png`,
`light.png`). Nothing was released or packaged.

## Staged: desktop UI gate after 0.2.0 (2026-11-23, project manager, local)

A **UI gate** on unreleased source after tag `v0.2.0`, reported by the
project manager. It isn't a release, and nothing was published.
The [Metro 0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local)
below is still the current final local result. Packaging tests and the e2e
scripts weren't rerun for this gate.

**Source.** The final application gate ran on commit
`13c80b4f682243ead3e13fc68d8a0db17e18fcf5`, 50 commits after `v0.2.0`. Its
last two app changes were:

- `ffd8978`: below 1100 points, Chat's agent runs open in an **Agent runs**
  dialog from a **Runs** button, instead of as a side panel.
- `13c80b4`: the composer hint stays beside **Ask agent** and **Send**, and
  keeps its full wording as its accessible label.

The narrow-Chat and composer checks below ran natively on this source
(renderer `3e3b6c7d85c5`). The other native reviews ran on the earlier
renderer builds named there.

| Check | Result |
| --- | --- |
| Desktop, from a clean `git archive` of `13c80b4`: NSH 0.6.1 `nsh test` | **234/234**, with zero errors, failures or skips. JUnit report `verified-13c80b4f6.junit.xml` |
| NSH 0.6.1 `nsh check` and `nsh build --release` at `13c80b4` | Pass |
| Focused tests in that run | An intact Chat draft, dispatch, and closing the runs dialog (Close, Escape) across widths. The composer hint at narrow widths. |
| Earlier desktop gates | `df5b8fa`: 229/229 from a clean `git archive`, with JUnit `final-nsh-test-df5b8fa.junit.xml`, plus check and release compile. `58a1b7d`: 229/229, plus check and release build. |
| `cargo test --locked -p metro-server`, all 18 nonempty server test binaries | 331/331 |
| Admin web page: browser checks, and color-contrast pairs | 19/19 checks, 68 pairs (the receipt doesn't break the pairs down further) |

**Native Linux GTK review, dark and light themes.** Renderer build ids are
recorded as reported.

- **Discovery states**, renderer `22cc1af11473`:
  - Search runs only on **Return**, with nothing sent while typing.
  - The scope and file-type chips work.
  - Zero-similarity results are folded under **Less relevant**.
  - The routing badge shows its percentage, with the egress warning,
    including that the connection's owner can see the requests and may pay
    for them.
  - Scheduled-task cards work, with **History** in the **More** menu.
- **Library home and its row menu**, recaptured at renderer `0d658fc75fcb`:
  - Library is a standalone page, and the media model is chosen in
    **Settings › Model providers**.
  - Each row shows **Open**. **More** holds **Index** or **Index again**,
    and **Delete…** for the uploader or the Space owner. Delete still asks
    first (`234c1fa`).
- **Audio**, renderer `9dfcee25955e` (`952bcee`):
  - The match band is shown, with one play/pause control. Its first play
    asks to start at the match unless the timeline was moved.
  - The host loaded the file's real duration (0:10).
  - In headless GTK it reported no playback times or progress. Native audio
    and video playback and seeking are **not** verified.
- **Mentions.** Typing `@` with the caret, then Down and Return, selected a
  mention without sending. The plain message then posted to Bob.
- **Scheduled task form**, an extra check at 1200×1000 in both themes:
  - New and Edit were each scrolled down to the enabled **Active**,
    **Cancel**, and **Schedule** or **Save** controls.
  - Pressing **Cancel** saved no task.

**Not covered by this gate:**

- Native Windows and macOS.
- Real vendor accounts or vendor sign-ins: none were used or recorded.
- Pretrained `google/embeddinggemma-2` ranking quality.
- The native file picker for Library uploads.
- Packaging and the e2e scripts.

**Core and compact windows: native GTK, before and after, dark and light.**

- **What was compared:** native `v0.2.0` (`3787f01`) against renderer
  `22cc1af11473`, which is the frozen app at `58a1b7d`. Both ran against a
  real local `metro-server` and `metro-runner`, with a scripted model.
- **The receipt:** stored outside the gallery, under
  `~/.cache/metro-release/desktop-refresh/core/`, with `HANDOFF.md` and
  `PROVENANCE.md`.
  - The final `SHA256SUMS.png.txt` lists 170 PNGs.
  - The capture tooling was at commit `d5258b3` for the first run, and at
    `3289ff8` and `6bd2d3b` for the narrow rerun.
  - The handoff archive is separate from the 0.2.0 artifacts.
- **Checked:** personal Chat with populated agent runs, a populated room with
  agent activity, a thread, **Model providers** with its setup flows,
  **Appearance**, and the account chrome.
  - Chat's **New task**: the dispatch form open, and the narrow layout with
    the runs hidden.
- **Profile Save at 780×810, the same geometry in both themes:**
  - Before, Save showed 23 px of its 36 px and was clipped by the modal.
  - After, all 36 px show, with 12 px of clearance.
  - The fixture was edited and Save pressed without scrolling.
  - In all four runs the server returned the intended display name and bio.
  - Afterwards, *Profile saved* showed in the fixed footer.
- **Admin page:** 19/19 browser checks and 68/68 measured contrast pairs
  (text, controls and focus), with the admin CSS at `2869c6b`. No auth or
  script changes.
- **Narrow Chat and composer: found, fixed, rechecked.**
  - Renderer `22cc1af11473` showed Chat's composer and header overlapping
    the runs at 860 px wide, with the runs shown.
  - The rerun used source `13c80b4`, renderer `3e3b6c7d85c5`, with 126/126
    runtime inputs matched, the same local server and runner, and both
    themes.
    - At 860, **Runs** opened in its own dialog. **Escape** and **Close**
      each closed it, and returned the typed draft unchanged.
    - At 1200, Chat's runs stayed inline.
    - The focused composer hint cleared **Ask agent** and **Send** in Chat
      at 1200 and 860, and in a room at 860 and 720.
    - At 720 the room hint wraps to two lines and ends with an ellipsis.
      Its accessible label keeps the full wording.
- **Still open, minor:**
    - The provider dropdown opens upward over the Documents & media heading.
      0.2.0 does the same.
    - After **Make default**, the media **Save** sits under the fixed footer
      notice until you scroll.

This gate makes no release, packaging or e2e claims.

## Final: Metro 0.2.0 local release, prepublication (2026-11-23, project manager, local)

This is the **current final local result** for Metro 0.2.0. It's local and
prepublication only: no public release or published image is recorded here.
The staged entries below it are historical.

**Source.** Tag `v0.2.0`, commit `1397150b8b0af43b4cc2cf26f25d8604d40bf6d3`,
tree `b9d5a2ea396b872df6b52374d5d040e66580e5f3`.

**Artifacts.** These are in `dist/release/`, with `SHA256SUMS` and a `.sha256`
beside each archive. `sha256sum -c SHA256SUMS` passed.

| File | Bytes | SHA-256 |
| --- | --- | --- |
| `Metro-0.2.0-windows-x64.zip` | 43927434 | `26ffbb2ecc0db1181ba8d46e43356723098a61824b3a983cda02f4d3303e6b22` |
| `Metro-0.2.0-linux-x64.tar.gz` | 37535065 | `6501380b6d7d7505ad842052f118f0f192c7907461f29e74f709807ae943a075` |
| `Metro-runner-0.2.0-linux-x64.tar.gz` | 1424758 | `192f0767e0b8011ca629a3df8aaac3eaf5254ecb8cfae9c709034932f6724fb3` |

| Check | Result |
| --- | --- |
| Embedded UI bundle | SHA-256 `c51c546b69782c12277855e481e0223dc0d58daceca0e39c9392f3cb959e8f9a`, reproduced independently |
| Archives | Architecture, notices, manifests and sidecar checksums all checked |
| `cargo fmt` and strict clippy | Clean |
| Rust tests (default parallel run) | 570 passed, 0 failed, 2 ignored on purpose |
| Earlier intermittent instance-lock assertion | Resolved: it was isolated in a dedicated test, with no production code changed |
| Desktop: pinned NSH `nsh check`, `nsh test` (`TZ=Asia/Manila`) and release build | Check passed, 159/159 tests passed, build green |
| End-to-end scripts (all 7) and packaging tests (6) | Passed |

**Fixed in this source, and covered by automated tests:**

- **Status badges.** The device connection and local tools now move from
  **Starting…** to *Serving from here* or *On* in the open view, with no
  need to reopen it. Pending updates are cancelled on sign-out and when the
  view closes.
- **Sidebar footer.** It shows the hosted local workspace by checking
  `onLocalWorkspace()`, never by guessing from a loopback address, so a
  manual port forward shows its actual URL.

**Linux GUI, from earlier receipts.** The packaged Linux GUI checks are
recorded in the
[UI validation](#staged-linux-ui-validation-of-the-in-app-device-flow-and-local-tools-2026-11-22-qa-local)
and [candidate QA](#staged-020-linux-candidate-local-workspace-and-desktop-qa-2026-11-22-project-manager-local)
entries below. They covered local persistence, avatars, timestamps, in-app
device setup with consent and an approved-model list, three **Ask agent**
replies from a fixture, and per-Space local tools. They weren't all run
again on these final archives. The *Dedicated token* and *Runner attached*
controls seen there are recorded as an observation only, not as something
this release changes.

**Windows, under Wine on Linux.** The polished ZIP (`26ff…`) isn't
byte-identical to the earlier one (`d836…`), because the renderer bytecode
was refreshed. Its native launcher, renderer host and `metro-server.exe`
are, though: they're the same verified bytes. Those checks were run with
the earlier ZIP. Its packaged launcher opened a Metro window, and its
server answered the health check. Over the API of that byte-identical
`metro-server.exe`:

- a managed user was created, and their token got `401` after it was
  revoked;
- the user's display name and bio were saved;
- a PNG avatar was uploaded and read back;
- a personal Chat message's UTC timestamp came back unchanged.

**Not covered:** the native Windows GUI, macOS, any real vendor account or
sign-in, and publishing on GitHub Releases or GHCR.

## Staged: Linux UI validation of the in-app device flow and local tools (2026-11-22, QA, local)

> **Historical.** Superseded by the [Metro 0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local).

A separate **internal UI-validation build** of the Linux desktop archive
(SHA-256 `a8d951da5cc280c8be0a288dbc1bd4aa6fe41cae1d133f453e8691a2922b019a`).
It isn't the 0.2.0 artifact recorded below, which is unchanged, and it isn't
a release. QA ran the archive's own launcher, packaged app and bundled
server in Debian 13 under GTK and Xvfb, with no network. Nothing was built
or swapped in, and neither the connector CLI nor a separate runner was
used. The only model endpoint was a local test fixture, never an external
provider.

**Device connection, in the app.**

1. **Use locally** opened a private workspace with no account or token.
2. **Settings → Model providers** showed vendor marks, and a single OpenAI
   row with its three ways to connect.
3. Choosing a self-hosted endpoint on this computer, then **Connect this
   device**, used the built-in wizard. Pairing stayed disabled until
   consent was given. No device token was shown, entered or copied, and
   the old `metro-connector` hand-off didn't appear.
4. The endpoint listed two models, and only one was approved. **Test
   connection** succeeded and listed only that model.
5. With it as the default chat model, **Ask agent** replied in a Space, in
   the Space again after signing out and back in (with no key re-entered),
   and in personal Chat after a full exit and relaunch. The fixture saw 2
   list requests, 3 completions, no rejected auth and no unexpected
   requests. Plain messages didn't call the model.
6. After sign-out there was no traffic to the fixture. On close, every
   Metro process and listener ended.
7. In the places sampled (process arguments, launcher and app output, the
   server log), no fixture key or recognizable token appeared. This was a
   sampled check, not a proof.

**Local tools.** QA turned them on from **Manage** for Space A, then
separately for Space B, with no runner installed or attached. Each Space's
`workspace.list` demo showed only its own marker file, with neither the
sibling Space's marker nor one outside the folder, and no model was called.
Turning B off returned it to *Off* and *No runner*, and A stayed *On*.
`workspace.read` and arbitrary paths weren't exercised.

**Still working after a relaunch:** the Settings window, avatar upload
through the GTK file picker, and workspace restore (room, timestamped
message, display name, avatar and demo history). Search asked for an
embeddings connection, and retrieval wasn't tested.

**What QA observed in this build.**

- A **Starting…** badge could stay shown after the device connection or
  local tools were already working, until **Manage connection** or the
  Space's Manage page was reopened. No workflow was blocked. Fixes are
  under way.
- In local mode, the sidebar showed the plain loopback address instead of
  an *On this computer* label. This build's source still placed the label
  without checking for the hosted local workspace. The final source
  (`b3ef2da…`, below) checks for it, and a test covers a manual localhost
  port forward. The final build hasn't been re-checked in the GUI.
- Under the local tools card, the Manage page also showed the general
  *Dedicated token* and *Rotate token* controls, and the room said *Runner
  attached*. No token was revealed. This is recorded as an observation
  only.

Out of scope: Windows, real vendor sign-in (OAuth), abnormal child-process
exit, and socket activation.

## Staged: final local 0.2.0 test artifacts (2026-11-22, project manager, local)

> **Historical.** Superseded by the [Metro 0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local).

These are **local test artifacts, not a release.** No binaries have been
published on GitHub, and pushing the source is still waiting on the
maintainer. At the time, the final gate stayed open: one parallel test was
intermittent (below), and full GUI QA was still under way. Both were
resolved for the final release.

**Source.** Commit `b3ef2dae69208af91a0f1ddfb2056207141c6b31`, tree
`b6499d58a0ca28e2f7548a1a4ab1f190bfea3b86`.

| Archive | SHA-256 |
| --- | --- |
| Windows desktop ZIP | `d836d6d0983121389a92e70641f4f4b2cb3fc24dedb3002b2d0844224b3df440` |
| Linux desktop archive | `7ab0b0f128848d2409669c736bd1643883fa9a94f35e719ef3e91eaf97449bc1` |
| Linux runner archive | `192f0767e0b8011ca629a3df8aaac3eaf5254ecb8cfae9c709034932f6724fb3` |

| Check | Result |
| --- | --- |
| Archive contents | Every manifest file verified, including the 21 vendor marks and their notices |
| Release JS bytecode | Exactly matches an independent build from source |
| Desktop `nsh test` (`TZ=Asia/Manila`) | 155/155 passed |
| Packaging unit tests | 6 passed |
| Linux launcher | Socket ownership, restart after a crash, current-bearer handling and shutdown verified |
| Windows archive, under Wine on Linux | The window opened and the bundled server answered `/healthz`. No native Windows run. |
| Windows server executable from this ZIP (`d836…`), under Wine, over its API | Passed: an admin created a managed account; that account set its display name and bio, uploaded a PNG avatar and read it back, and posted a personal message whose stored UTC time came back intact; after the admin revoked the token, it got `401`. No Windows GUI interaction and no production vendor. |
| Linux runner archive, on Debian 12 | A real confined workspace read passed |
| `cargo fmt` and strict clippy | Passed |
| Full parallel Rust gate | **Not clean yet:** one intermittent assertion (an immediate re-acquisition in the exclusive-lock test). Run alone, the affected connector library passed 61/61. Still being investigated. |
| End-to-end scripts on the integrated code | All 7 passed |
| Shared dev service, updated | `/admin`, `/v1/me`, `/v1/me/profile` and `/v1/admin/users` verified; an anonymous profile request got `401` |

Still under way: full GUI QA of the in-app device and model flow, and of
local tools, without any CLI.

## Staged: 0.2.0 Linux candidate, local workspace and desktop QA (2026-11-22, project manager, local)

> **Historical.** Superseded by the [Metro 0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local).

Staged evidence for a **locally built 0.2.0 candidate**, reported by the
project manager. It isn't a release: nothing has been published. It isn't
the final gate either, which stays pending until the integration receipts,
with the latest full test counts, are in.

**Linux candidate GUI QA.** The real packaged launcher and bundled server
ran in Debian 13 under Xvfb, as a non-root user, from a read-only install,
with Docker `--network none`.

1. **Open local workspace** opened a local workspace with no token and no
   remote service.
2. QA created a Space and posted a message, which showed its time.
3. In **Settings** (a window over the app) → **Profile**, QA saved a
   display name and a synthetic PNG avatar chosen through the **native
   Linux file picker**. The avatar showed next to the message.
4. QA saw the centered search box at the top, and the vendor-grouped
   provider dropdown: OpenAI is one row, with three ways to connect.
5. After quitting, every listener and child process had ended.
6. On reopening, the same local room, the message, and the saved profile
   and avatar were all still there
   (screenshots `local-workspace-relaunch.png` and `settings-profile.png`
   in `docs/screenshots/` at `89eedf7`; the first was removed and the
   second retaken in the 0.7.0 screenshot refresh). Both screenshots were
   checked for sanitization.

| Item | Result |
| --- | --- |
| In-app device bridge with the bundled server, in a separate packaged smoke | Passed |
| Device-connection setup screens in the candidate | Still show older `metro-connector` wording; being fixed. In-app device setup wasn't verified end to end in this candidate; it later was, against a local test endpoint ([above](#staged-linux-ui-validation-of-the-in-app-device-flow-and-local-tools-2026-11-22-qa-local)). |
| Windows x64 candidate, under Wine on Linux | A Metro window started and the bundled server answered `/healthz` with `200`. No check of drawing or input, and no native Windows run. |
| Live dev service | The new profile and timestamp read endpoints were checked |
| Rust integration tests | 566 passed, 0 failed, 2 ignored on purpose |
| Strict clippy | Passed |
| `tests/e2e/smoke.py` and `tests/e2e/threads.py` against the server built with timestamps and profiles | Passed |

**Later receipts, same day.** The final local button label is **Use
locally** (accessible id `open-local`), replacing the candidate's *Open
local workspace*, which the steps above record as seen. Provider marks are
21 bundled monochrome SVGs (`@lobehub/icons-static-svg`, MIT), with no
network fetch, and names and sign-in options are grouped by vendor. The
conversion of message times to the local time zone is verified by tests
with `Intl` time zones. The packaged pairing buttons are now **Connect this
device** and **Manage connection**. An end-to-end proof of pairing was
pending at this point; it was later recorded against a local test endpoint
([above](#staged-linux-ui-validation-of-the-in-app-device-flow-and-local-tools-2026-11-22-qa-local)). All seven current end-to-end scripts
(`smoke.py`, `threads.py`, `settings.py`, `device_connector.py`,
`intelligence.py`, `schedules.py`, `library.py`) passed in an independent
run. Local tools (read-only
`workspace.list` and `workspace.read`, per Space) are covered by the app's
and server's tests but aren't in a recorded packaged GUI run.

Not covered: native Windows, macOS, any real vendor account, and Documents
& media in the candidate. The native file picker was verified for the
profile picture only, not for library uploads, and audio and video playback
and seeking weren't tested.

## Staged: admin panel, local accounts, runner package and release targets (2026-11-22, project manager, local and dev service)

> **Historical.** Superseded by the [Metro 0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local).

Staged evidence, reported by the project manager. It isn't a final gate.
The next final gate is still pending integration receipts, and the gate
below stays the current one until then. **Nothing has been released.**

| Item | Result |
| --- | --- |
| Backend tests covering the current admin routes (`/admin`, `/` redirect, `GET\|POST /v1/admin/users`, `PATCH /v1/admin/users/{id}`, `POST\|DELETE /v1/admin/users/{id}/token`) | 302 passed |
| Admin panel browser suite, against a mock server | 19/19 passed |
| Admin panel in headless Chromium against a real `metro-server` with a throwaway, isolated database | Passed: see below |
| Dev service deployment | `/admin` and its assets served; an authenticated admin JSON request succeeded; an anonymous one got `401`. Checked through the service's own bound dev address, which these docs don't name. |
| Prebuilt Linux runner package | Assembled locally, checksum validated, and a real `workspace.read` smoke against a fixture server passed |
| Windows server build | Cross-built, started under Wine, and `/healthz` returned `200`. Not a GUI check, and not native Windows. |
| Release target names | Verified as targets: `ghcr.io/wnzn/metro-server:<tag>`, `ghcr.io/wnzn/metro-runner:<tag>`, `Metro-0.2.0-windows-x64.zip`, `Metro-0.2.0-linux-x64.tar.gz`, `Metro-runner-0.2.0-linux-x64.tar.gz`, each with `.sha256` |

**The headless browser run, step by step:**

1. Signed in to the panel as the environment bootstrap admin.
2. Added a managed user in the panel.
3. With that user's returned bearer token, `GET /v1/me` returned `200` and
   the admin user list returned `403`.
4. Rotated the token in the panel. The old token returned `401` at once.
5. Revoked the token in the panel. The new token returned `401`.
6. Signed out.

No secret was logged, and no screenshot was taken.

Not yet recorded:

- Publishing any release file or image. Nothing has been released.
- The runner package as a published release download, and the runner
  image pulled from GHCR.
- The desktop app on native Windows, or any Windows GUI run.
- The desktop changes that were planned at the time. Most of them were
  later checked in the 0.2.0 Linux candidate
  ([below](#staged-020-linux-candidate-local-workspace-and-desktop-qa-2026-11-22-project-manager-local)).

## Staged: profiles and message times API (2026-11-22, project manager, local)

> **Historical.** Superseded by the [Metro 0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local).

Server-side receipts. Not a final gate, and nothing has been released. The
desktop interface for both features is pending and not verified.

| Item | Result |
| --- | --- |
| Server tests | 323 passed. The lanes' suites overlap, so don't add this to other counts. |
| Profile routes | `GET` and `PATCH /v1/me/profile` with `{id, display_name, bio: null\|string (≤ 280), avatar_version: null\|string}`. Avatars: PNG or JPEG, raw ≤ 1 MiB and ≤ 4096 px a side, re-encoded to a PNG ≤ 256 px a side with no metadata. Reads limited to yourself and current Space co-members, with no admin bypass. |
| Event times | Every HTTP event has an additive `created_at`: RFC 3339 UTC with milliseconds, or `null`. It's immutable server time on posted and returned messages, events stay sorted by id, and no time is invented. |
| Agent context | `sent_at` on current and earlier user-context messages and on a parent thread's task, while earlier assistant replies stay plain assistant text; plus the server's UTC time at run start. Verified with a scripted provider and a device connection across Chat, rooms, threads and schedules. |

Not recorded in this entry: the desktop app. Profile editing and avatars
were later verified in the 0.2.0 Linux candidate, and the live dev
service's profile and timestamp reads were checked
([below](#staged-020-linux-candidate-local-workspace-and-desktop-qa-2026-11-22-project-manager-local)).

## Demonstrated: final local gate with Documents & media (2026-11-22, primary workspace, local)

This was the current gate for the Documents & media build, and the 0.2.0
local release above supersedes it overall. It ran on the primary workspace, with every
full-process script using the same verified final binaries. The [System One
milestone gate](#historical-final-gate-for-the-system-one-milestone-2026-11-22-independent-reviewer-local)
below is kept for the record and is superseded by this one.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check`, strict `cargo clippy --locked --workspace --all-targets -- -D warnings`, `git diff --check` | pass |
| `cargo test --locked --workspace --no-fail-fast`: **497 passed, 0 failed, 1 ignored** (a doctest). All 7 Docker sandbox tests ran, against a pinned image. | pass |
| Locked debug builds of `metro-server`, `metro-runner` and `metro-connector`, and the locked release `metro-connector` | pass |
| All **seven** full-process e2e scripts: [smoke](../tests/e2e/smoke.py), [threads](../tests/e2e/threads.py), [settings](../tests/e2e/settings.py), [device_connector](../tests/e2e/device_connector.py), [schedules](../tests/e2e/schedules.py), [intelligence](../tests/e2e/intelligence.py) and [library](../tests/e2e/library.py). `library.py` ran twice. | pass |
| Media reference service: the 83 hardened worker tests, and `tests/e2e/library_reference.py` (Metro through the real reference HTTP app, with the test-only encoder) | pass, as [below](#demonstrated-documents--media-with-synthetic-fixtures-2026-11-22-qa-local) |
| Desktop: `nsh check`, `nsh test .` **106/106**, and the build. There are 6 native Linux captures. | pass |

**`library.py`'s expectation was changed once, for correct behaviour.**
When a model share is revoked, the borrower's later search now gets `200`
with **empty results**. There are no file identifiers, no hits, and no
model call. Indexing again with that connection is refused. The script used
to expect an error there.

Every model in this gate was a local fixture, a scripted endpoint or a
test-only encoder. **No pretrained `google/embeddinggemma-2` weights were
downloaded, and no ranking quality was tested.** No commercial vendor was
validated. Native audio and video playback, seeking, and the native file
picker (portal) weren't verified. **Nothing was published or released.**

## Historical: final gate for the System One milestone (2026-11-22, independent reviewer, local)

Superseded by the [Documents & media gate](#demonstrated-final-local-gate-with-documents--media-2026-11-22-primary-workspace-local), and then by the [0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local). It's kept as a record of that milestone.

An independent reviewer ran this on the primary checkout with Rust 1.98.1.
It supersedes the earlier backend gate below. The full report and the test
log were local files (`/tmp/opencode/metro-intelligence-primary-gates.md`
and `metro-intelligence-workspace-test.log`) and aren't in the repo.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo test --locked --workspace --no-fail-fast`: **403 passed, 0 failed, 1 ignored** (a connector doctest). By crate: auth 37, connector 76, model-protocol 13, runner 64, server 213. All 7 Docker sandbox tests ran, against a pinned Alpine image. | pass |
| Locked debug builds of `metro-server`, `metro-runner` and `metro-connector`, and `cargo build --locked --release --bin metro-connector` | pass |
| `docker build --target server` and `--target runner`. Both images run their binaries as non-root, with networking disabled. | pass |
| Workspace example check, `actionlint`, and Compose service selection (default and registered runner) | pass |
| All six e2e scripts, run separately against `target/debug` within CI deadlines: [smoke](../tests/e2e/smoke.py), [threads](../tests/e2e/threads.py), [settings](../tests/e2e/settings.py), [device_connector](../tests/e2e/device_connector.py) and [intelligence](../tests/e2e/intelligence.py) (60 s each), and [schedules](../tests/e2e/schedules.py) (150 s; it took 57 s) | pass |
| Supplemental: `schedules.py --live-recurring`, a real scheduled occurrence on the live clock ([details](#demonstrated-scheduled-prompts-end-to-end-2026-11-22-scheduler-lane-local)) | pass |
| Desktop: `nsh check`, `nsh test` 99/99 and `nsh build App.tsx`, with the native screenshots checked ([details](#demonstrated-desktop-model-routing-sharing-and-route-attribution-2026-11-22-frontend-lead-local)) | pass |

Every vendor-facing check used local fixtures or scripted models.
**Commercial vendors haven't been validated**: no real TypeSafe, OpenAI,
Anthropic, Gemini or embeddings account, no live ChatGPT sign-in, and no
production OIDC. Nothing was published.

## Earlier backend gate (2026-11-22, integrator, local)

This is superseded by the final gate above. It ran on the primary workspace,
with registered runners, model connections and the device connector. It covers the Rust workspace and the
end-to-end scripts. The desktop results are listed separately
([below](#demonstrated-native-desktop-2026-11-22-frontend-local)).

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo test --locked --workspace`: 298 passed, 0 failed, 1 ignored (a doctest). This includes the Docker sandbox tests, run against a pinned Alpine image (`METRO_TEST_DOCKER_IMAGE` set). | pass |
| `cargo build --locked --release --bin metro-connector` | pass |
| `python3 tests/e2e/smoke.py --timeout 60`, against rebuilt binaries | pass |
| `python3 tests/e2e/threads.py --timeout 60`, against rebuilt binaries | pass |
| `python3 tests/e2e/settings.py --timeout 60`, against rebuilt binaries | pass |
| `python3 tests/e2e/device_connector.py --timeout 60`, against rebuilt binaries | pass |
| Compose with a shared organization runner ([below](#demonstrated-compose-with-a-shared-organization-runner-2026-11-22-integrator-local)) | pass |
| `actionlint` on `.github/workflows/ci.yml` | pass |

The workspace tests include:

- **The server's tests:**
  - Native Anthropic and Gemini fixtures.
  - Keyless local endpoints, which send no auth header.
  - The base URL allowlist, and no redirects.
  - Encrypted keys bound to their owner and connection.
- **The connector's tests:**
  - The library tests, the Claude adapter's tests among them, run against a
    stub CLI and a stub Anthropic API.
  - `--test companion`: the real connector binary against loopback Metro
    fixtures.
  - `--test openai_oauth`: Sign in with ChatGPT against an inert fixture with
    fake OIDC, JWKS, token, revocation, model and SSE endpoints, plus a
    scripted browser.
- **The runner's tests:** registered runner and per-Space sandbox tests.

All of these use fixtures. None used a vendor account, a real CLI or a paid
model. Nothing was signed or published.

## Demonstrated: first Spaces build (2026-11-22, integrator, local)

These are earlier results for commit `d3a435a`, from before registered
runners, model connections and the device connector. For Rust and the e2e
scripts, the gate above supersedes them, and the
[desktop section](#demonstrated-native-desktop-2026-11-22-frontend-local)
supersedes the desktop rows. They're kept for the Compose dedicated-runner
check.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings` | pass |
| `cargo test --workspace --locked`: 155 tests, including the Docker sandbox tests (`METRO_TEST_DOCKER_IMAGE` set) | pass |
| `python3 tests/e2e/smoke.py --timeout 60`: real server and runner binaries | pass |
| `python3 tests/e2e/threads.py --timeout 60`: real server binary | pass |
| Compose from the current `Dockerfile`, as an isolated project (details below) | pass |
| `actionlint` on `.github/workflows/ci.yml` | pass |
| Desktop: `nsh check` clean, and `nsh test` 22/22 (headless, fake server) | pass |
| Desktop, native Linux GTK capture against the real server and runner on a dedicated Xvfb display: six screenshots, listed below | pass |

**Both e2e scripts use a local scripted model.** It is an OpenAI-compatible
stand-in that returns fixed replies and tool calls. The server, Rig, the
runner and the database are real. These scripts prove the wiring, not the
behaviour of any real model.

What the two scripts cover:

- **`smoke.py`:** Space privacy and membership, runner token rotation, and two
  runners, each listing only its own workspace's marker file.
- **`threads.py`:**
  - A parent agent creates a child thread, sends it a follow-up, and the
    child's results are mirrored to the parent.
  - Access to personal Chat and to runs.
  - An agent turn answered with a reaction alone.

**Compose (isolated project, no model):**

- The server became healthy with no runner and no model.
- A member's Demo in an unpaired Space returned `409`, and an outsider got
  `404`.
- The owner paired the bundled runner.
- Bob's Demo returned `202`, and the `tool_result` listed that runner's own
  fixture workspace.

The six screenshots from this run have since been replaced by the
captures listed under the native desktop section.

## Demonstrated: settings, registered runners and device connections (2026-11-22, integrator, local)

This section shows what the two newer e2e scripts check. Their final run is
part of the backend gate above.

The scripts run real locked builds of `metro-server`, `metro-runner` and
`metro-connector`. The only models are local scripted providers that you
supply yourself (BYOK). No paid or vendor sign-in is involved.

What the two new scripts cover:

- **`settings.py`: providers.**
  - The catalog lists `openai`, `anthropic`, `gcp.gemini` and `custom`, plus
    the allowed base URLs, without calling any provider.
  - Each user's connections are private.
  - A keyed connection and a keyless manual one work, with live model
    listing.
  - The default persists.
  - A two-turn Rig tool exchange runs on the initiator's own connection, and
    no other user's prompt or answer leaks in.
  - A personal Chat message can pick a different, non-default connection for
    that one reply, and the saved default stays unchanged.
  - Keys appear in neither API responses nor the SQLite file.
  - Deleted connections are gone.
- **`settings.py`: runners.**
  - Personal and organization runners get distinct credentials, with the
    right visibility and `can_manage`.
  - The dedicated view works, and a dedicated token stops working once it's
    revoked.
  - A registered credential without protocol 2 gets `426`.
  - The shared runner's claim names the right Space, and results from a
    runner that doesn't own the job get `404`.
  - Deleting a runner detaches it everywhere, and its credential gets `401`.
  - Demo never calls the model.
- **`device_connector.py`.**
  - A `device-openai-compatible` connection pairs with a `metro_pc_` token.
    `GET …/device-token` reports `paired`, `online` and `last_seen_secs`.
  - A personal Chat turn runs through the connector to a loopback vendor,
    including a tool round trip.
  - Model listing is relayed as `{}`.
  - Rotation leaves the old credential with no stale work, and another
    user's device never claims Alice's job.
  - The profile directory is mode 700.
  - The vendor key never appears in Metro's SQLite file or server output.

These prove the wiring with scripted models. They don't show the behaviour
of a real model or vendor account.

## Demonstrated: Compose with a shared organization runner (2026-11-22, integrator, local)

This used the real `reusable-runner` Compose profile, the runner image, and a
named workspace volume.

| Check | Result |
| --- | --- |
| Alice and Bob each own a Space, and both attach the same organization runner | pass |
| The runner creates a separate `spaces/<sid>/` for each Space in the named volume, owned by UID 1000 | pass |
| Each Space's Demo lists only its own marker file, never the other Space's | pass |
| The same isolation holds after the runner container restarts | pass |
| The legacy dedicated `runner` profile still lists the sample workspace | pass |
| `compose.provider-key-file.yaml` mounts the key file exactly as documented | pass |
| `actionlint` on `.github/workflows/ci.yml` | pass |

## Runner image and workspace volume (2026-11-22, docs writer, local)

Run against the working tree while registered runners were being built. It
checks only the Docker steps in [runners.md](runners.md). It doesn't involve a
server, a registered credential or a claimed job.

| Check | Result |
| --- | --- |
| `docker build --target runner -t metro-runner:docs-check .` from the repo root (Docker 29.9.1) | pass; repo tree unchanged |
| A new named volume mounted at `/workspace` in that image is owned by `metro` (1000:1000), and the image's user can create `spaces/<sid>` in it | pass |
| `alpine/git:2.47.2` as `--user 1000:1000` with `HOME=/tmp` clones into an existing, empty `/workspace/spaces/<sid>` on that volume, and the runner image lists it | pass (local source repo) |

## Demonstrated: native search and scheduled tasks screens (2026-11-22, frontend lane, local)

These checks ran natively in NSH against the real backend. Embeddings and
System One were keyless loopback fixtures, and the chat model was the
scripted stand-in. The full desktop gate later passed with these screens
integrated (see *desktop model routing, sharing and route attribution*).

| Check | Result |
| --- | --- |
| 11 focused desktop tests for search, scheduled tasks and routing | pass |
| [semantic-search](screenshots/semantic-search.png): one search across everything the user can read. The results came from Chat and Space rooms, with the *Reranked by System One* badge and per-result labels such as *System One relevance 0.95*. Both appear only because the fixture's System One endpoint scored every result. | pass |
| [scheduled-tasks](screenshots/scheduled-tasks.png): daily, weekday, one-time and paused tasks. The next firing is shown in the task's IANA zone and in UTC. A one-time task actually fired: it now reads *No more firings*, and its history shows *Dispatched*. | pass |

These are the revised captures. The fixture's scores and order show that the
wiring works. They say nothing about ranking quality with a real model.

## Demonstrated: desktop model routing, sharing and route attribution (2026-11-22, frontend lead, local)

Desktop gate on the shared checkout, from `apps/desktop` with NSH 0.6.1,
after the Search and Scheduled tasks screens were integrated:

| Check | Result |
| --- | --- |
| `nsh check` | pass |
| `nsh test`: 99 tests in 14 files, including `src/routing.test.ts` (7), `src/features/RoutingSettings.test.tsx` (11), `src/features/RouteAttribution.test.tsx` (4) and the discovery lane's 11 | pass, 0 failed |
| `nsh build App.tsx` | pass |

The tests run against the in-memory fake server. They cover pickers that
offer only models of their own capability that the user can use, opt-ins
that are off by default, the classifier needed for routing and
classification, the server's bounds (at most 16 use cases, keys
`[a-z][a-z0-9_]{0,31}`, a minimum of 0.5 for "asking the agent"), a revoked
share flagged and refused on save, and a late routing answer that never
lands after sign-out. For capabilities and sharing they cover separate
defaults per capability, sharing with chosen Spaces then revoking it, a
borrower who can pick the model but never sees its key, an outsider who
can't see it, and a ChatGPT sign-in shared only as a preset. For route
attribution they cover one row with a badge, the reason shown only when
opened, no connection IDs, and the composer never sending `addressed_by`.

Native screenshots came from `apps/desktop/dev/screenshots/capture-routing.sh`.
It ran the real `metro-server` (`target/debug`, SHA-256 `3725ad18…9173`, a
newer build than the one in the binaries note) and four loopback fixture
vendors from `tests/e2e/intelligence.py`, with throwaway keys.
`model-routing.png` was then recaptured with the corrected fallback text
against `target/debug/metro-server` SHA-256 `8e468d96…c469`. After that
change, `nsh check` passed and `nsh test` passed 99/99.

| Shot | What it shows | Result |
| --- | --- | --- |
| [model-routing](screenshots/model-routing.png) | Classifier, routing on, use cases each with its answering chat model; one is Bob's connection shared with Acme | pass |
| [model-routing-dataflow](screenshots/model-routing-dataflow.png) | Classification opt-in, embeddings model, and *Where your text goes* naming each endpoint | pass |
| [model-sharing](screenshots/model-sharing.png) | A self-hosted local model shared with one Space, with the owner-visibility and billing warning | pass |
| [route-attribution](screenshots/route-attribution.png) | A real turn: Alice's unaddressed message judged by the System One fixture under her opt-in (*agent · detected by System One*), routed to *Incident review* and answered by Bob's shared fixture endpoint; the group opened to its route | pass |

The script's secret scan found no token or key under the output or the
checkout. The app ran from a disposable copy, so no step file was written
into the checkout. The `p 1.00` and the replies come from the fixtures and
say nothing about a real model.

**Not demonstrated:** a real TypeSafe, OpenAI or embeddings vendor, and a
device (`metro-connector`) connection in these shots.

## Demonstrated: classification, routing, sharing and search end to end (2026-11-22, integrator, local)

`python3 tests/e2e/intelligence.py --timeout 60` passed against the
**primary workspace's locked binaries**, not a snapshot. It ran real
`metro-server` and `metro-connector` processes, with loopback inference
fixtures for chat, embeddings and the System One wire. Each fixture counts
the calls it receives. An earlier run of the full workflow on an integration
snapshot, which included the `no_match` branch, is superseded by this one.

**Exactly one typed question per System One request.**

| Message | System One calls | Chat calls |
| --- | --- | --- |
| `@bob` only (people only) | none | none |
| Unmentioned, classification on, uncertain answer | one `noul`, no `choice` | none; the agent didn't start |
| Unmentioned, classification on, confident answer | one `noul`, then a separate `choice` | one turn, on the routed connection |
| Explicit `@agent` | one `choice`, no `noul` | one turn |

**Failures and fallbacks.**

- A valid explicit `no_match` was answered by the configured default
  connection only (`source: routing_default`). No other model was called.
- When the routed answering model failed, the error was visible in the room,
  and only that model was called. No other model was billed.
- When the addressing decision failed, only System One was called. No
  routing question was asked, no answering model was called, and no agent
  run started.
- A routing failure, or a revoked classifier, stopped the turn visibly,
  without calling the default model.

**Sharing and search.**

- Chat and embeddings connections were shared across users, both on a
  local endpoint and on a device. They worked, and stopped when revoked.
- The semantic-search shortlist was reordered by pointwise System One
  calls over the real System One wire, to the fixture.
- No credential was exposed to the borrower.
- **Server-stored borrowed connections** are rechecked for System One
  decisions and embeddings too. When the share is revoked or changed, an
  in-flight answer or vector is withheld. A request already sent upstream
  can't be unsent.

**Not demonstrated:** a real TypeSafe account, a cloud embeddings vendor,
production authentication (OIDC), or a real chat vendor. This run is
included in the [final gate](#historical-final-gate-for-the-system-one-milestone-2026-11-22-independent-reviewer-local). The per-lane test
counts in the sections below apply only to their own lanes and runs.

## Demonstrated: scheduled prompts end to end (2026-11-22, scheduler lane, local)

The scheduler lane reported these runs. Both black-box runs use the real
`metro-server` binary, dev-token users, a temporary SQLite database, the
real clock, and local scripted OpenAI-compatible model stubs that count
every call. No real vendor model was involved.

| Check | Result |
| --- | --- |
| `python3 tests/e2e/schedules.py --timeout 150` | pass |
| `python3 tests/e2e/schedules.py --live-recurring`: a real hourly cron task. Its first occurrence, due 06:53Z, fired once, and `next_run_at` moved to 07:53Z. | pass |

What the black-box run showed:

- **Accepted once, as the creator.** A once task in personal Chat and one in
  a Space room each posted their prompt once, under the creator's identity,
  and the agent answered once.
- **`dispatched` means accepted, in Chat too.** The stub held the personal
  Chat inference open. History already had exactly one `dispatched` entry,
  and the Chat had no final answer yet. Personal Chat now behaves the same as
  a Space room.
- **Revocation.** After the creator left the Space, nothing was posted and
  no model was called. The task was paused, and the failure was recorded,
  with a notice in the creator's personal Chat.
- **No fallback.** When the creator's default connection was a paired but
  offline device, neither a model stub nor the `METRO_MODEL` fallback was
  called, and the failure was visible.
- **Pause, resume, edit and delete** behaved as documented.
- **Restart.** After a SIGKILL, finished occurrences weren't replayed. An
  occurrence that fell due while the server was down, still inside the
  5-minute grace, ran exactly once after the restart.

**Not demonstrated:** a real vendor model, or a long-running deployment. The
desktop screen is covered [above](#demonstrated-native-search-and-scheduled-tasks-screens-2026-11-22-frontend-lane-local).

## Scheduled prompts: unit and component tests (2026-11-22, scheduler lane, local)

These are the focused tests for the code in `crates/server/src/schedules.rs`,
`schedules/cron.rs` and `crates/server/tests/schedules.rs`. The end-to-end
runs above build on them.

| Check | Result |
| --- | --- |
| 30 unit tests (`src/schedules/tests.rs`, `src/schedules/cron.rs`), with an injected clock and a fake submitter. They cover cron parsing, `Asia/Manila` daily and DST zones, validation, the 50-task cap, owner-only `404`, Space membership and room scope, revocation that pauses and notifies, cancel on edit or pause after claim, no catch-up on resume, a single `missed` entry, recorded errors with no retry, a hung submission becoming `unknown`, concurrent ticks submitting once, a unique-occurrence guard, a restart marking `interrupted`, bounded history, and moving a task to personal Chat | pass |
| 2 HTTP component tests (`tests/schedules.rs`): API shapes, owner-only access, validation and Space access, over real HTTP. They don't start the scheduler loop. | pass |

## Model capabilities and sharing: component tests (2026-11-22, providers lane, local)

The providers lane reported these component tests green, including
`crates/server/tests/provider_sharing.rs` over real HTTP. They ran against a
loopback fixture that speaks System One, embeddings and Chat Completions,
and records every request it receives.

They covered:

- per-connection private defaults, and one default per fixed capability;
- the provider ids `systemone`, `custom-systemone`, `openai-embeddings`,
  `custom-embeddings`, `device-systemone` and `device-embeddings`;
- share management by the owner only, with `personal`, `spaces` and
  `organization` visibility;
- use in a Space only while both people are members;
- borrowed use on the owner's endpoint, with no key or URL in any response;
- revocation stopping the next request, with server and device work
  rechecked;
- subscription presets never running on someone else's account. In
  `presets_never_bill_an_api_key_and_stop_when_revoked`:
  - a borrower with only a working OpenAI API-key connection got a clear
    error, `ready: false`, and no upstream call;
  - with their own `device-openai-oauth`, the preset ran on their device;
  - revoking stopped the next request before it reached the device, and
    withheld an answer the device was still producing;
  - no request ever went anywhere else;
- fingerprints following model edits.

**Not demonstrated:**

- Any real commercial provider: TypeSafe, OpenAI embeddings, or a shared
  real account.
- A live Sign in with ChatGPT preset. Sharing end to end with fixtures is
  covered by `tests/e2e/intelligence.py` ([above](#demonstrated-classification-routing-sharing-and-search-end-to-end-2026-11-22-integrator-local)).

## Semantic search: unit and HTTP tests (2026-11-22, search lane, local)

The search lane reported these results for `crates/server/src/search.rs`,
`search/` and `crates/server/tests/search.rs`. Every model call went to a
loopback fixture that speaks the OpenAI embeddings wire and the System One
wire, and records what reached it.

| Check | Result |
| --- | --- |
| 14 unit tests (`src/search/tests.rs`). They cover: normalized vectors ranking by meaning, not length; System One reordering the shortlist; a rerank failure falling back visibly; malformed System One answers not being used as scores; other people's Chats and other Spaces never reaching the model; leaving a Space hiding its results and deleting its vectors; access revoked between retrieval and results being honoured; a destination-restricted connection skipping its Space; a fingerprint change reindexing and a dimension change being refused; incremental indexing; only messages and agent replies being indexed; deterministic ties; request validation; and vector checks with top-k ordering | pass |
| 4 HTTP tests (`tests/search.rs`): real HTTP through the real provider layer, against the loopback fixture | pass |

**Not demonstrated:** a real embeddings vendor or cloud account, Ollama, or
a real TypeSafe account. The end-to-end run and the desktop screen are
covered by the sections above.

## Demonstrated: grouped agent activity (2026-11-22, frontend, local)

This run is newer than the native desktop run below. It supersedes that
run's test count and its two agent captures. It used NSH 0.6.x on native
Linux GTK, against the real `metro-server` and `metro-runner`.

| Check | Result |
| --- | --- |
| `nsh test`: 66/66, headless, against a fake server. This includes activity tests where people's messages arrive in the middle of a live agent turn. | pass |
| A native capture of a live turn, collapsed as **Metro is thinking…** with 2 steps: [agent-thinking](screenshots/agent-thinking.png) | pass |
| A native capture of the finished turn, **Metro’s activity**, opened to its `workspace.list` call and the runner's listing: [agent-activity-expanded](screenshots/agent-activity-expanded.png) | pass |
| Demo shows as one collapsed **Runner activity** group, never as "thinking" or under a person's name | pass |

What these show, and what they don't:

- Each agent turn is one collapsed group, identified by the server's
  activity metadata.
- The only "thinking" text is the live label. Metro shows no chain of thought
  of its own, and none was invented. A step counts as thinking only if the
  server or provider labels it that way.
- The turn ran through Rig with a real tool call on the runner, but the model
  was the local scripted stand-in, whose reply says "Scripted test model".
  No real model was used.
- This run's other captures were refreshed too: `room-runner`, `chat-runs`
  and `thread`.

## Demonstrated: native desktop (2026-11-22, frontend, local)

This run used NSH v0.6.1, on native Linux GTK. Its test count was superseded
by the [grouped activity run](#demonstrated-grouped-agent-activity-2026-11-22-frontend-local).

| Check | Result |
| --- | --- |
| `nsh check` | pass |
| `nsh test`: 52/52 at the time, headless, against a fake server | pass |
| `nsh build App.tsx` | pass |
| Dark by default, with Light and System applied live | pass |
| Agent activity (tool calls, tool output, and thinking and progress summaries) starts collapsed, while errors and final messages stay visible | pass |
| Six screenshot runs against the assembled real server and runner, 1200×780 in the default dark theme | pass |
| A scan of the captures found no tokens or keys | pass |

The captures are in `docs/screenshots/`:

- **Settings:**
  [settings-runners](screenshots/settings-runners.png),
  [settings-providers](screenshots/settings-providers.png),
  [settings-device-onboarding](screenshots/settings-device-onboarding.png),
  [settings-appearance](screenshots/settings-appearance.png),
  [settings-space-runner](screenshots/settings-space-runner.png).
- **Refreshed in the same run:**
  [room-runner](screenshots/room-runner.png),
  [chat-runs](screenshots/chat-runs.png),
  [thread](screenshots/thread.png),
  [space-members](screenshots/space-members.png),
  [connection](screenshots/connection.png),
  [connection-error](screenshots/connection-error.png).

What they show, and what they don't:

- `room-runner` shows the attached runner's Demo output, collapsed. The
  current capture, from the grouped activity run, shows it as one *Runner
  activity* group.
- `settings-providers` shows a **keyless, locally scripted** model listing.
  The device connection shows as offline.
- `settings-device-onboarding` shows the terminal-wizard guide, with the token
  masked.
- None of them shows a real vendor sign-in or a real model.

The native Linux app needs glibc ≥ 2.39, GTK ≥ 4.14 and WebKitGTK 6.0.

## Demonstrated: Documents & media with synthetic fixtures (2026-11-22, QA, local)

These results come from QA and the service lane. This writer didn't rerun
them. Every model in them was synthetic.

**`tests/e2e/library.py`.** It ran against the real `metro-server` and
`metro-connector` from the primary workspace, and passed three times. The
media vendor was a loopback **scripted** service that extracts text and
returns vectors deterministically. It showed the following:

- **PDF.** A valid PDF went over the wire as its raw bytes, and the search
  hit was located on **page 2**.
- **DOCX.** A valid DOCX gave a hit in **paragraph 2**, with text offsets and
  an extracted excerpt.
- **Device relay.** A real 3 MiB PNG and a payload of **exactly 8 MiB**
  went through the real `metro-connector` companion unchanged. The relay
  enforces per-caller and per-connection budgets. The server allows 4 media
  calls at once, 2 per person and 3 per connection, and it doesn't
  serialize a large body just to measure its size.
- **Content beats file names.** With scripted vectors, the matching content
  outranked a file whose name was misleading.
- **Access.**
  - Out-of-scope reads were blocked, and nothing was sent anywhere for
    them. That includes `Range` and `HEAD` requests.
  - Results were withheld when the member was removed during a search.
  - Removing a member and adding them back dropped only that person's
    index. The Space's files and other members' indexes stayed.
  - An uploader's own access to an original still depends on current
    membership. Adding someone back restores their access to the originals
    but not their old index. Nothing already sent is clawed back.
  - Deleting a connection, changing its model or revision, or narrowing a
    grant purged the affected index rows straight away. A stale write that
    was still in flight couldn't bring them back.

**Reported separately by the final owners.**

- **Upload settings.** All eight `METRO_LIBRARY_*` settings were checked.
- **Compose media stack.** The runtime has a limit of 256 processes and the
  default 8 GiB `METRO_EG2_MEMORY_LIMIT` cap, which is a ceiling, not a
  measured need. The import step is capped at 256 MiB. Landlock started
  under Docker's default profile.

**Reference service (`services/embeddinggemma2/`), after hardening.**
These results come from the service lane. They supersede the earlier 54
tests.

| Check | Result |
| --- | --- |
| `uv run --frozen pytest -q` on the host | **83 passed**, including 9 isolation, 17 wire and 4 admission and deadline tests, plus a fail-closed `503` test |
| `docker build --target test` (BuildKit, UID 10001) | 83 passed |
| The test image under `--read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges --network none` | 83 passed |
| The runtime image bound to `0.0.0.0` without a key | refused to start, as designed |
| The hardened runtime image: non-root, `--read-only`, noexec tmpfs, `--cap-drop ALL`, `no-new-privileges`, `--pids-limit 256`, `--memory 6g`, the key file mounted read-only, with a random-init model | The sandbox self-test passed at startup. `/v1/models` without the key returned `401`. A PDF with one text page and one scanned page decoded through the worker. PID 1 had `CapEff=0`, `NoNewPrivs=1` and `Seccomp=2`. |
| A probe with harmless test files, on the host (Linux 6.12, Landlock ABI 6) | **Denied:** a sibling job's files, `/proc/<parent>/environ`, `/etc/hostname`, loopback TCP, a UNIX socket, signals, `ptrace` and `process_vm_readv` against the parent, and fork and exec. **Allowed:** threads, a signal to itself, its own workdir, importing numpy. The child environment held only allowlisted keys. |
| `scripts/plumbing_check.py` (before hardening) | The real Sentence Transformers and Transformers code and the pinned processor ran on a **random-init 2-layer** copy of the model. Every modality gave finite, unit-length 768-dimensional vectors, and the prefixes matched `prompt_name` exactly. |
| `tests/e2e/library_reference.py` | Metro uploaded, indexed and searched synthetic TXT and PNG through the service's real HTTP app with its **test-only** encoder. The real locators came back, the TXT had an excerpt, and the PNG had none. |

The isolation was checked only with Docker 29.9.1's default seccomp profile
on that Linux 6.12 host. Podman, Kubernetes and gVisor weren't checked.
**No pretrained weights were used in any of these runs.**

**Desktop (frontend lane).**

- With NSH 0.6.1, `nsh check` was clean. `nsh test .` passed **106/106**
  twice: 7 new library tests and the 99 earlier ones. The first build
  passed.
- There were three native Linux runs against the real server binary
  (sha256 `99865f44…d7ca04b`), with a **scripted** media endpoint. They
  produced six screenshots: `docs/screenshots/library-{assets,search,open-page,open-image,revocation-before,revocation-after}.png`.
  See [library.md](library.md#in-the-desktop-app).
- **Removal.** When Bob was removed while viewing a Space file, his viewer
  closed and only his personal files stayed listed. The server answered
  `404` to his next read.
- **Uploads.** The files in the captures were uploaded through the real
  authorized HTTP upload. The native file picker was tested headless only.
- **PDF and DOCX** open as their indexed page or section text, with the
  location and a save of the authenticated original. There's no
  full native renderer.
- **Images** previewed natively.
- **Audio and video:** a WAV's duration loaded. Native playback and
  seeking were **not** verified, because the capture machine had no sound
  device.
- **Temporary files.** The Linux temporary file used for audio and video is
  removed on close, sign-out, loss of membership and startup. Copies saved
  to Downloads can't be clawed back.

**Not shown:**

- any ranking by the pretrained `google/embeddinggemma-2`, because no
  weights were downloaded and the real-weight smoke wasn't run,
- retrieval quality on real files,
- decoder isolation on any other kernel or container runtime,
- any real remote endpoint or vendor.

## Verified: Windows x64 portable package, built on Linux (2026-11-22, packaging, local)

This is a local, **unpublished** desktop client package built from the
working tree. It isn't signed and isn't a release. It wasn't run on native
Windows.

| Item | Value |
| --- | --- |
| File | `dist/windows/Metro-windows-x64.zip`, with `Metro-windows-x64.zip.sha256` beside it |
| Version | 0.1.0 |
| Size | 26,288,229 bytes |
| SHA-256 | `5d42a80326485f484cd8addf330129984d0a80db073501e92c90fd78ce07dfed` |
| Contents | `Metro/Metro.exe`, `Metro/nsh/app.json`, `Metro/nsh/bundle.nshc`, `Metro/LICENSE-APACHE` |

**How it was built.** On a copy of the current `apps/desktop`, the Linux NSH
CLI ran `nsh package App.tsx --target windows --out <output>`, with
`NSH_RUNTIME` pointing at the `nsh/runtime` directory of the pinned official
Windows distribution. Both the CLI and the Windows distribution are official
[longbridge/nsh v0.6.1](https://github.com/longbridge/nsh/releases/tag/v0.6.1)
release assets.

| Check | Result |
| --- | --- |
| The ZIP's CRCs | pass |
| The Windows distribution matches the official v0.6.1 release digest | pass |
| `Metro.exe` is a PE32+ x86-64 GUI executable | pass |
| `Metro.exe` matches the official v0.6.1 Windows release runner | pass |
| An independent `nsh build App.tsx --release` on the live working tree gave a bundle identical byte for byte to the shipped `Metro/nsh/bundle.nshc` | pass |
| `nsh test .` on that snapshot, headless: **106/106** | pass |

**What the package needs and holds.**

- 64-bit Windows 10 1809 or later, or Windows 11.
- The Microsoft Visual C++ v14 x64 runtime (`VCRUNTIME140.dll` and
  `VCRUNTIME140_1.dll`). Windows N editions may also need the Media Feature
  Pack, because the executable imports `mfplat.dll` and `mfreadwrite.dll`.
- It contains no credentials and no server. People connect it to a Metro
  server, over HTTPS when the server is remote.

**Wine smoke test (QA).** On Linux, under Wine 10.0 on Xvfb with software
graphics, QA launched the shipped `Metro.exe` from an unrelated working
directory. It opened a window titled Metro, 1100×720, and stayed running for
the whole 20–25 second observation. The window showed only a dark
background, and no Connect form was visible. No token was entered, and the
server connection and sign-in weren't tested.

**Not shown:** launching, rendering, input or sign-in on native Windows.

## Not demonstrated

This is the historical gap list from the local QA cut, not the release
status. See the [0.4.0 release record](#published-metro-040-2026-11-25-github-release-v040)
for subsequent publication and native CI evidence.

- Deployment behind a real OIDC provider (Ory Hydra, Authelia or authentik).
  Auth is covered by `crates/auth`'s tests against a local stand-in provider.
- Inference with a real or paid model.
- Any server-side catalog adapter against its real vendor with a real
  account. Only fixtures have been used.
- `device-openai-oauth` with a live ChatGPT sign-in or real inference, or any
  plan's limits.
- `device-claude-code` with a real Claude Code CLI or a real Console key.
- Publishing images to GHCR from a `v*` tag.
- A full scan of logs and the database for leaked tokens. The code is written
  never to log tokens, but no exhaustive scan was done.
- The desktop app on macOS, or on native Windows. Windows has run only
  under Wine, using the launcher and server executables that are byte-identical
  in the final ZIP ([0.2.0 local release](#final-metro-020-local-release-prepublication-2026-11-23-project-manager-local)).
- A recorded desktop GUI run on a Linux distribution other than Debian 13
  (for example Arch or CachyOS). Their runtime package names are documented
  as troubleshooting only.
- Monitoring and the app's installer-requested personal runner with a real
  account, or outside the native Debian GTK run of the
  [57409bb setup cut](#staged-installers-and-setup-at-57409bb-2026-11-23-project-manager-local). A device-local failure (including the
  ChatGPT diagnostics of `9144e1c` and `38749f3`) wasn't injected there.
- The desktop GUI after a CachyOS install: the CachyOS run covered the
  installer and `--install-deps` only.
- `install-metro-windows.ps1`, `install-metro-macos.sh` and the
  `metro-runner-container` scripts in any recorded run, and the desktop on
  native Windows or macOS.
- Any tagged CI release, signed build or published GHCR image.
- Automatic vendor or CLI sign-in from the app, or a real vendor account
  through the in-app device flow. That flow was verified only against a
  local test endpoint.
- Signing or publishing a release.
- Documents & media with the pretrained `google/embeddinggemma-2`: no
  ranking or retrieval quality on real files, no measured memory or timings,
  and decoder isolation checked only on one Linux 6.12 host with Docker
  29.9.1 ([library.md](library.md#not-yet-recorded)).
- Commercial vendor validation for the System One milestone
  ([system-one.md](system-one.md)): any real TypeSafe, cloud embeddings
  (OpenAI) or Ollama call from Metro, or a shared real account. Its local
  gates all passed ([above](#historical-final-gate-for-the-system-one-milestone-2026-11-22-independent-reviewer-local)).

## Reproduce

Run from the repo root.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --locked --bin metro-server --bin metro-runner --bin metro-connector
cargo test --workspace --locked --no-fail-fast
cargo build --locked --release --bin metro-connector
python3 tests/e2e/smoke.py --timeout 60
python3 tests/e2e/threads.py --timeout 60
python3 tests/e2e/settings.py --timeout 60
python3 tests/e2e/device_connector.py --timeout 60
python3 tests/e2e/schedules.py --timeout 150
python3 tests/e2e/schedules.py --live-recurring   # optional: waits for a real hourly cron firing
python3 tests/e2e/intelligence.py --timeout 60
python3 tests/e2e/library.py              # default --timeout 120
```

The media reference service's own checks are weight-free, and run from
`services/embeddinggemma2`: `uv run --frozen pytest -q`, or `docker build
--target test .`. On a new host or container runtime, run the test image
with the runtime's restrictions, using the command in
[its README](../services/embeddinggemma2/README.md#tests-and-checks).
`tests/e2e/library_reference.py` needs the service's Python environment.
CI runs it inside the service's test image with `--network none`. See
`.github/workflows/ci.yml`.

The Docker sandbox tests in `cargo test` are skipped without Docker. To run
them in full, first load a local image pinned by digest that contains
`/bin/sh`, `id`, `ls`, `grep` and `sleep`. The final gate used a pinned Alpine
image. BusyBox works too:

```sh
docker pull busybox:1.37
export METRO_TEST_DOCKER_IMAGE="$(docker image inspect --format '{{index .RepoDigests 0}}' busybox:1.37)"
cargo test -p metro-runner --locked --test docker_sandbox
docker ps -a --filter label=dev.metro.runner=1    # expect nothing left behind
```

Desktop, from `apps/desktop`: `nsh check`, `nsh test` and `nsh build App.tsx`.
`nsh check` and `nsh test` are headless, and the tests use an in-memory fake
server. To recreate the native
screenshots against real binaries, see
[development.md](development.md#screenshots-native-linux-isolated).

To check Compose by hand, follow the [README quickstart](../README.md). In a
throwaway checkout, set `COMPOSE_PROJECT_NAME` in `.env` to keep the run
isolated.
