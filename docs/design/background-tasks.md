# Design: background tasks and runner OS reporting (Metro 0.7.4)

Status: **working design, not user documentation.** Nothing here is
implemented. Whether this file ships is decided later. The owner decided
the former open questions (§9) and added the composer command control
(§10). AGENTS.md is binding
wherever this design and it disagree; any disagreement is a bug in this file.

## 0. The request, as scenarios

The owner asked:

> I want the agent to be able to start background tasks, and we should be
> able to see what background tasks are running, how many, and have a button
> to stop it, and it should inform the agent that it was stopped etc. The
> runner should also know and be able to inform the agent if it's running in
> Windows/Linux/Mac etc.

The owner's binding decisions (summarized): a background task is a
background shell command on the Space's runner; it outlives the run that
started it; when it ends or is stopped the agent is woken in the room or
thread where it was started (or told inside the starting run if that is
still live); a **Tasks** tab in the inspector lists tasks with a **Stop**
button, and the minimized strip shows a running count; every runner kind
reports OS family, OS version, architecture and shell, and the prompt and UI
show it.

Reviews check these literal scenarios:

1. *"Start the dev server."* In room `#web`, Alice asks `@builder`. The agent
   calls `workspace_task_start {"command": "npm run dev", "label": "dev
   server"}`. Under the default shell policy (`approve`) an approval card
   appears; the owner approves. The tool returns at once with
   `tk-…`. The run ends. The task keeps running.
2. *"How many tasks are running?"* Bob opens `#web`. The minimized inspector
   strip says **1 task**. He opens the **Tasks** tab and sees `npm run dev`,
   "dev server", `@builder`, started by Alice in `#web`, running 12 min, with
   the last lines of output.
3. *"Stop it."* Bob (a plain member) presses **Stop**. The runner terminates
   the whole process tree. A `task_ended` row appears in `#web` ("Stopped by
   Bob"). A new `@builder` run starts in `#web` acting as Alice and says
   something like "The dev server was stopped by Bob."
4. *"Run the test suite in the background and tell me if it fails."* The
   task exits with code 1 an hour later; `@builder` is woken in that room and
   reports the failure using the output tail and `workspace_task_output`.
5. *"Start the build and keep going."* The same run starts a task, then
   works on something else. The build ends while the run is still going: the
   run gets the news at its next model call; no second run starts.
6. *"Is the runner Windows?"* The prompt says: "This Space's runner is
   Windows (10.0.22631, x86_64); workspace_shell runs cmd.exe." Space
   settings → Runner and the inspector show "Windows 10.0.22631 · x86_64 ·
   cmd.exe".
7. The runner restarts. The task is shown **Lost** and the agent is woken
   with "the runner restarted".
8. An old (0.7.3) runner serves the Space: no task tools are offered; the
   prompt says why in one sentence; the Tasks tab says the runner needs
   0.7.4.

## 1. Vocabulary and states

- **Task**: one shell command started in the background on the Space's
  runner, in the Space root, under the same shell, environment, sandbox and
  jail rules as `workspace.shell`. Id `tk-` + 16 lowercase hex, chosen by the
  server.
- **States** (server, stored): `starting` → `running` → `stopping` →
  ended, where *ended* is one of:
  - `exited`: the process ended on its own (`exit_code` or `signal`);
  - `stopped`: someone or something asked it to stop (`stop_reason`:
    `person` | `agent` | `runner_changed` | `runner_shutdown`);
  - `lost`: Metro can no longer account for it (`stop_reason`:
    `runner_restarted` | `runner_unreachable` | `runner_lost`).
  If a stop was requested and the process then exits on its own, the result
  is `stopped` with the requester kept and the exit code recorded.
- **Runner offline** is not a state. It is computed at read time from the
  last report (see §3.6) and shown as a warning on running tasks.
- **Wake**: the agent being told that a task ended, either by delivery into
  the live starting run or by a new run (§4).

## 2. Runner OS reporting (all runner kinds)

### 2.1 Wire

Runners already send a presence body with each claim (`{"runner": {...}}`,
parsed leniently by `crate::updates::parse_presence`: unknown fields are
ignored, so older servers are unaffected). Two fields are added:

```json
{"runner": {
  "version": "0.7.4", "channel": "release", "install": "managed", "self_update": false,
  "platform": {
    "os": "linux",                 // linux | macos | windows
    "os_version": "Ubuntu 24.04.1 LTS",
    "arch": "x86_64",              // std::env::consts::ARCH
    "shell": "/bin/sh",            // "/bin/sh" | "cmd.exe"
    "sandbox": "none"              // none | docker
  },
  "features": ["tasks_v1"]
}}
```

The MCP/skills capability report (`POST /v1/runner/capabilities`) is **not**
used: its `Report` is `deny_unknown_fields`, so a new field would make older
servers reject the whole report.

Sources:

| Runner | os / os_version | shell | sandbox |
| --- | --- | --- | --- |
| Standalone Linux runner (`crates/runner`) | `linux`; `PRETTY_NAME` from `/etc/os-release`, else `uname` release | `/bin/sh` | from `METRO_SANDBOX` |
| Built-in desktop runner, Linux | as above | `/bin/sh` | `none` |
| Built-in desktop runner, macOS | `macos`; `kern.osproductversion` via `sysctlbyname` | `/bin/sh` | `none` |
| Built-in desktop runner, Windows | `windows`; `RtlGetVersion` major.minor.build | `cmd.exe` | `none` |

With `sandbox: docker` the command runs in the Linux container, whatever the
host's OS; the prompt says so (§5.5).

`features: ["tasks_v1"]` is sent only by runners that implement §3. The
desktop's read-only "Use locally" pairings (`desktop_tools.rs`, `worker.rs`)
send neither field and never get tasks.

### 2.2 Server validation and storage

All of it is untrusted, and it is shown to members of **every** Space the
runner serves and placed in system prompts, so it is validated strictly in
`parse_presence`:

- `os`: one of the three, else `other` (shown "Unknown OS").
- `os_version`: at most 64 chars, kept only from `[A-Za-z0-9 ._()/+-]`;
  anything else is dropped (field becomes null). This is the prompt-injection
  guard. Letters and spaces can still spell words, so prompts show it as a
  quoted reported value.
- `arch`: `[a-z0-9_]{1,16}`, else null.
- `shell`: `/bin/sh` or `cmd.exe`, else null. `sandbox`: `none` or `docker`.
- `features`: known values only (`tasks_v1`); unknown ones are ignored.

Stored durably in a new table. The database compares the values and orders
observations even when two server processes briefly overlap:

```sql
CREATE TABLE IF NOT EXISTS runner_hosts (
    runner_key  TEXT PRIMARY KEY NOT NULL,   -- runner:<id> | space:<sid>
    platform    TEXT NOT NULL,               -- validated JSON object
    features    TEXT NOT NULL,               -- JSON array
    generation  INTEGER,                     -- dedicated token: runner generation, like runner_capabilities
    reported_at INTEGER NOT NULL,            -- milliseconds; when the values changed
    observed_at INTEGER NOT NULL             -- nanoseconds; latest accepted observation
);
```

The row is deleted with the runner (`runner_deleted`) and the Space
(`space:<sid>` in `space_deleted`). A dedicated token's row counts only for
the generation it was sent under, like `runner_capabilities`. It is kept
durable so the UI can describe an offline runner and a run can be told the OS
right after a server restart.

Semantics (implemented in L4):

- The row is **per runner key**, not per Space: a registered runner's report
  describes it in every Space it serves. `tasks` is `supported` when the
  row's `features` has `tasks_v1`, `unsupported` when a row exists without
  it (a runner older than 0.7.4 claims with neither field, which is stored
  as platform `null` and features `[]`), and `unknown` when there is no row
  (never claimed on this database), or, for a dedicated token, no row for
  the Space's current runner generation (a new token claims afresh).
- Every read (capabilities, runner views, the tasks list, runs) goes
  through the database, so every server process on it agrees. An unchanged
  report advances `observed_at` but leaves `reported_at` unchanged. The
  write rechecks the presented token for both runner kinds and refuses
  older observations and superseded dedicated generations.

### 2.3 Where it shows

- `GET /v1/spaces/{sid}/capabilities` → `runner` gains
  `"platform": {os, os_version, arch, shell, sandbox} | null` and
  `"tasks": "supported" | "unsupported" | "unknown"` (unknown: never claimed
  since it was attached).
- Runner views (`GET /v1/runners`, `/v1/runners/{id}`) gain `platform`.
- The prompt runner note (§5.5). The UI (§7.6).

## 3. Runner side

### 3.1 Shared wire types (`crates/runner-ext/src/tasks.rs`, new)

One crate, so the standalone runner, the desktop runner and the server agree:

- `Platform`, `Features` with the validation above (`Platform::sanitize`).
- `TaskReport`, `ReportedTask`, `Ended`, `ReadAnswer` (runner → server) and
  `TaskOrders`, `ReadOrder` (server → runner), with bounds. Both are parsed
  entry by entry, so one bad entry never wedges the channel (§3.4); only an
  unusable body (oversize, not an object, bad `instance` or `gen`) is
  refused as a whole. Unknown fields are ignored; an unknown state, `how`
  or `reason` parses as `unknown`. Anything new that a peer must act on
  needs a new feature name (for example `tasks_v2`) and is used only when
  the other side announced it.
- `StartArgs`, `StartResult` (the start job), `clean_output` and `tail_of`
  (output text), `exit_code_from` (Windows exit codes as `u32`).
- Constants: `TAIL_BYTES = 4096`, `RING_BYTES = 1 MiB`,
  `READ_MAX = 64 KiB`, `REPORT_EVERY = 2 s`, `STOP_GRACE = 5 s`,
  `RETAIN_ENDED = 30 min`, `MAX_REPORT_BYTES = 512 KiB`.

### 3.2 Jobs

Only **start** is a job (it needs the shell policy, approval and assignment
fence, and the same lease rules as any job):

`workspace.task_start {"task_id": "tk-…", "command": "…", "label"?: "…"}`

1. Validate as `workspace.shell` (1..=16 KiB, no NUL) and `task_id` format;
   refuse an id this runner already holds.
2. There is **no limit** on how many tasks run (owner decision, §9 Q2).
   Memory stays bounded per task (§3.3).
3. Spawn as the shell tool does (host: `/bin/sh -c` with the cleared
   environment `PATH`, `HOME`, `LANG`, `TERM=dumb`, `METRO_SPACE_ROOT`;
   Windows: `cmd.exe /d /s /c` with the Windows extras), stdin null, in its
   **own process group** (Unix `process_group(0)`) or **job object**
   (Windows, `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`). With docker the task
   gets the shell container (root mounted read-write, same hardening:
   read-only rootfs, `--cap-drop=ALL`, `no-new-privileges`, pids, memory and
   CPU limits, unprivileged user) **with one difference: network access**
   (owner decision, §9 Q6). Task containers omit `--network=none` and use
   the docker daemon's default network. `workspace.shell` containers keep
   `--network=none`. `exec::Mount` gains a `network: bool` field, true only
   for tasks, and a test pins both. Never a Metro token in the environment
   (the existing tests are extended to tasks).
4. Register in the task table with the next `gen` (a per-process counter).
5. Wait up to 2 s or until it exits, then answer:
   `{"task_id","instance","gen","state":"running"|"exited","exit_code"?,"signal"?,"tail","output_bytes"}`.

The job ends there; the process does not belong to the job. The job
heartbeat thread is not used for tasks (their liveness is §3.4).

Docker containers for tasks get the extra labels
`dev.metro.task=<task_id>` and `dev.metro.runner.instance=<instance>`.

### 3.3 The task table and output

- Memory is bounded **per task**: a 1 MiB output ring, a 4 KiB tail and
  two reader threads or tasks. There is no task count limit and no
  runner-side memory guard (owner decision). Total memory grows with the
  number of tasks agents start; docs say so (§8.1).
- One `TaskTable` per runner process (standalone) or per built-in runner
  record for the app's lifetime (desktop; see §3.7), holding, per task:
  Space id, process/group or job handle, container ref, `gen`, start time,
  state, a **1 MiB ring buffer** of merged stdout+stderr in arrival order with
  absolute byte offsets (`total`, `dropped`), and the tail-change counter.
- Two reader threads (standalone) or tasks (desktop) per task drain the pipes
  continuously, so a chatty process never blocks.
- When the top shell exits, whatever is still in its group or job is killed
  (as for `workspace.shell`), so an ended task leaves nothing behind.
- **Stop**: Unix `SIGTERM` to the group, after `STOP_GRACE` `SIGKILL`;
  docker `docker stop -t 5` then `docker rm -f` then the client's group;
  Windows `TerminateJobObject` (no graceful signal without a console; stated
  in docs).
- Ended tasks keep their full buffer for `RETAIN_ENDED` so the woken agent
  can read more output. Afterward either runner can keep only the bounded
  tail and metadata if the terminal receipt is still owed (§3.9). Reads then
  return an empty range at the original end (`from = to = dropped = total`).
- Output text sent anywhere is lossy UTF-8 with control characters other
  than `\n` and `\t`, and invisible or bidirectional formatting characters
  (every Unicode `Cf` character, supplementary-plane tags included, plus
  U+2028/U+2029: `is_format_char`, the same predicate labels and incoming
  text are checked with), replaced by U+FFFD; `\r\n` and a lone `\r`
  become `\n`; ANSI escapes are stripped. An escape never consumes `\r` or
  `\n`, and every form (CSI parameters and intermediates, OSC/DCS/APC/PM/SOS
  strings, `ESC x`) shares one budget of 1 KiB after the `ESC`
  (`MAX_ESCAPE_STRING`), checked before each character, so a multibyte
  character never crosses it (`clean_output`). It is
  still untrusted: whoever wraps it in `<task-output id=…>…</task-output>`
  escapes anything in it that looks like the closing delimiter.

### 3.4 The task channel: `POST /v1/runner/tasks`

A separate thread (standalone) or task (desktop), independent of the claim
loop, so stops and reads work while a long `workspace.shell` job runs.

When it reports:

- once when a `tasks_v1` runner starts (an empty report, so the server can
  mark a previous instance's tasks lost at once);
- every `REPORT_EVERY` while it holds any task (running or retained);
- immediately, woken by a condvar or `Notify`, when a task's state changes.

Request:

```json
{
  "instance": "ri-0123456789abcdef",
  "gen": 42,
  "tasks": [
    {"id": "tk-…", "space_id": "s-…", "state": "running",
     "started_at": 1764633600000, "output_bytes": 12345,
     "tail": "… at most 4096 bytes, only when changed since last acknowledged …"},
    {"id": "tk-…", "space_id": "s-…", "state": "ended",
     "ended": {"how": "exited", "code": 1}, "ended_at": 1764637200000,
     "output_bytes": 99, "tail": "…"}
  ],
  "reads": [
    {"id": "rd-…", "task_id": "tk-…", "ok": true, "from": 0, "to": 4096,
     "total": 12345, "dropped": 0, "text": "…"}
  ]
}
```

`ended.how` is `exited` (with exactly one of `code` or `signal`),
`stopped` (`reason`: `requested` | `runner_shutdown` | `server_unknown`,
with the exit `code` or `signal` when known) or `failed` (`reason`:
`wait_failed`). Exit codes are reported with `exit_code_from`, so a Windows
code is its `u32` value. `instance` is random per process (standalone) or
per app start (desktop). `gen` is the table's counter when the report was
taken. Every **v1** report lists **every** task the runner holds (it is a full
report). Peers that negotiate paging use §3.8 instead; never send a partial
report to this endpoint.

- An ended entry owes its explicit final tail until a terminal receipt or
  authoritative `forget` (§3.9), not merely a `200`. A running entry
  carries its tail only when it changed. `ended_at` is
  `max(now, started_at)` (`ReportedTask::ended`), and the server accepts
  an `ended_at` before `started_at` (a clock step).
- To stay within `MAX_REPORT_BYTES`, the runner leaves out (and sends
  later) running tasks' tails first, then read answers, then ended tasks'
  final tails, never a task entry (`TaskReport::shrink_to_fit`). A tail it
  left out doesn't count as acknowledged.
- Values a peer doesn't know parse as `unknown` (state, `how`, `reason`);
  the server treats such a task as ended (§3.6).

The server parses the report entry by entry (`TaskReport::parse_lenient`).
An entry that doesn't parse or validate, or whose id is listed more than
once, is left out; its task id goes into `stop` + `forget` of the response,
and a rejected read answer fails the read that waits for it. Only a body
that can't be used at all is refused: `413` when larger than
`MAX_REPORT_BYTES`, `400` when it isn't a JSON object, `instance` or `gen`
is invalid, `tasks` is missing or not an array (`null` included: the list
is authoritative, so the start-up report sends `"tasks": []`), or `reads` is
present but not an array (`reads` may be omitted).

Response `200`:

```json
{"stop": ["tk-…"], "forget": ["tk-…"],
 "reads": [{"id": "rd-…", "task_id": "tk-…", "offset": null, "max": 16384}]}
```

- `stop`: stop these (§3.3). An unknown, foreign or fenced-off task is always
  in `stop` + `forget`.
- `forget`: drop the record now (no retention).
- `reads`: answer in the next report (`offset: null` means the last `max`
  bytes). At most 4 per response.

The response body is at most `MAX_REPORT_BYTES`, the runner's receive
limit. The server builds it with `TaskOrders::into_response`: when it would
be larger, `forget` ids are left out first, then read orders (both are sent
in a later response; a missing `forget` only delays dropping a record).
`stop` ids are never left out: if they alone don't fit, the server answers
`413` with no body, which the runner maps to stop-all. A report that
`parse_lenient` accepts can't cause this by itself (each rejected entry
costs more bytes in the request than its id in `stop`), only together with
many rows in `stopping`.

The runner also reads the response entry by entry (`TaskOrders::parse`):
every valid `stop` and `forget` id is applied, a malformed id or read order
is skipped, and read orders beyond 4 valid ones are ignored. Only a body
that isn't a JSON object (or is larger than `MAX_REPORT_BYTES`) is
unusable, and the runner treats it like a transport failure (retry).

Status handling (`ReportOutcome::of_status`), consistent with job
heartbeats:

- `401`: the credential is refused (revoked, rotated away, Space deleted):
  **stop every task this runner holds** and stop reporting.
- `404`/`405`: the server doesn't know tasks (it was downgraded): stop every
  task (fail closed).
- `400`/`413`/`422`: the server can't use the report at all, and sending it
  again wouldn't help: stop every task (fail closed).
- other statuses (`5xx`, `429`, …) and transport failures: retry; never
  stop because of them.

Runners feed every exchange to `Supervision` (`record(status | transport
failure)`, then `must_stop_all`), which applies these rules and records the
last accepted (`200`) exchange.

**No supervision lease** (owner decision, §9 Q8): a runner never stops its
tasks because it can't reach the server. Tasks keep running through an
outage; once the runner reaches the server again, any pending Stop (in
`stop`) and any credential refusal (`401` and the other stop-all statuses)
take effect at that exchange.

### 3.5 Shutdown and crash

- Graceful shutdown (SIGINT/SIGTERM; the desktop app quitting, signing out,
  or `stop_all`): stop all tasks with reason `runner_shutdown`, send one last
  report, exit.
- Crash or `kill -9`: Windows job objects kill the tasks when the OS closes
  the handle. On Linux, `PR_SET_PDEATHSIG` reaches only the top shell; on
  macOS it doesn't exist. So the runner keeps a mode-600 state file
  (`tasks-state.json`; standalone: in the runner's state directory, never
  under a Space root; desktop: in the built-in runner's identity folder) of
  `{instance, tasks: [{id, pgid, pid, start_time}]}` (desktop layout below).
  Recovery needs a leader that still matches the recorded group and start
  time (Linux `/proc/<pid>/stat` field 22, macOS `proc_pidinfo`). For Docker it runs
  `docker rm -f` on containers labelled `dev.metro.task` whose
  `dev.metro.runner.instance` is one of the state file's previous instances.
  The server marks those tasks `lost` (§3.6).
- **Limits of the crash sweep (docs must say so, L9):** it kills a task's
  process group only while that group's leader (the task's shell) is still
  alive with the recorded start time. If the leader has exited by the time
  the runner starts again, whatever it left in the group keeps running. A
  process that leaves the group (`setsid`, `setpgid`, a daemonizing
  program) is never in the group, so neither a stop nor the sweep reaches
  it. Nothing runs until the runner starts again (no sweep while the app or
  runner is down). The desktop sweeps one identity (server and account) when
  its runner starts. Windows needs no sweep: the job object ends the task
  when the app dies, except for the known job-assignment race.
- **Desktop crash recovery is narrower than a live stop.** It opens a
  Linux pidfd for a journal from this boot, checks the recorded identity and
  signals through that handle only. Linux 6.9+ can direct a pidfd signal to the group. Where
  pidfds work but group signalling does not, Metro stops only the leader;
  descendants may remain. On macOS or if no pidfd is available, the
  desktop does not signal a recovered PID or group: a separate identity
  lookup followed by a numeric signal cannot rule out PID reuse.
- While the runner runs, the group is signalled only while its leader is
  verified to be the runner's own unreaped child (`waitid` with
  `WNOHANG | WNOWAIT`: running, or exited and not yet reaped; the zombie
  keeps the pid and so the group id). A leader that is no longer its child
  (`ECHILD`) is never signalled again. After the shell exits, the group is
  killed. For background tasks on Linux the runner then checks for live
  group members while the leader is still unreaped; this requires a visible
  `/proc` in the runner's PID namespace and `openat2` support. The scan
  stays on the verified procfs mount, refuses masked entries, and uses
  bounded reads with the same deadline as shutdown's group check. The
  runner disarms before reaping and never signals that numeric group
  afterward. If it times out or can't inspect the group (including on
  macOS), it reports cleanup as unconfirmed and preserves the recovery
  record. A start result still carries the shell's exit status if observed;
  it does not certify cleanup. Foreground shell jobs do not wait for this
  additional check. The
  desktop stores one private, size-bounded record per Unix process in
  its identity folder's `task-journal-v3/`; there is no aggregate
  journal admission limit. A fixed wrapper waits on a private pipe until
  the record and directory entries are synced; EOF leaves the command
  unrun. A failed save stops and reaps the child without publishing a
  registration generation. Publishing and assigning `gen` happen together.
  Only instances no longer alive in the app are swept. The desktop keeps
  current-boot orphan records which may still describe surviving processes.
  It preserves corrupt, unsupported and ambiguous legacy journals without
  signalling from them. A verified previous-boot legacy journal can be
  archived without signalling. A valid current-boot legacy journal is
  archived only after all migrated records are durable; intermediate
  failures do not lose the original.
- **Handoff (desktop).** A table that is stopping (sign-out, switch, a new
  registration) does so in the background. A new table for the same
  server, account and runner sends no report, and its claim loop takes no
  job, until the old table's last report is done (bounded by its drain
  deadline). App exit starts stopping tasks first and gives the whole exit
  (session close, task drain and last report, local server stop) one
  deadline. The desktop cancels and joins the ordinary report loop
  before attempting the final report. A cancelled or timed-out request
  can still have reached the server; strict ordering requires server-side
  instance fencing. The launcher allows an update only when local task
  cleanup and local server shutdown are confirmed. An unconfirmed local
  stop is a failure even if the drain attempt returned before the launcher
  deadline; failed delivery of the final report alone is not a process
  failure.
- Self-update replaces the process: graceful shutdown first. See §9, Q5.

### 3.6 Server reconciliation of reports (in `crates/server/src/tasks.rs`)

In the reconciliation transaction, Metro rechecks the presented token
and the runner generations seen at authentication. A token refused since
authentication gets `401`; a still-valid token with a changed assignment
snapshot gets `409` and retries. Neither changes rows or gets read orders.

For each reported task, the server checks the row exists, its `runner_key`
is this credential's key, its Space is served by this credential now, and
the Space's current fence (`spaces.runner_drop_before`) equals the row's
`fence`. If not, the task goes in `stop` + `forget`. Otherwise:

- `running` and row `starting` → `running`; record `instance`, `reg_gen`.
- the tail is kept **in memory only** (per task, last value), for the UI and
  `task_list`;
- `ended` → in one transaction: set the ended state and fields, store
  `final_tail` (≤ 4 KiB), write the `task_ended` event, insert the
  `pending_wakes` row (§4). Ended rows the runner still reports are ignored
  (idempotent), except that a missing or provisional `final_tail` takes the
  first confirmed final tail reported later by the original bound instance
  on the same assignment fence (the runner deferred it, §3.4).
- `failed` (any reason), an unknown `how` and an unknown state are stored as
  `lost` / `runner_lost`, keeping any exit code or signal reported.
- Rows in `stopping` are listed in `stop` on every response until they end.
- An entry `parse_lenient` rejected counts as omitted (below), and its id
  is in `stop` + `forget`.

**Lost**, for `running`/`stopping` rows of this `runner_key`:

- report from a different `instance` than the row's → `lost` /
  `runner_restarted`;
- report from the same instance with `gen ≥ reg_gen` that omits the task →
  `lost` / `runner_lost` (the `gen` check removes the race between a start
  result and a report snapshot taken before the spawn);
- a sweeper every 30 s: no report from the key for `LOST_AFTER` = 2 min (the
  same as the existing runner online window) → `lost` / `runner_unreachable`.
  After a server start the baseline is the start time. If that runner reports
  the task again later, the row is ended, so the runner is told to stop it.

An end reported for a row whose start result hasn't been processed yet
(`start_ack` false, independent of whether the runner observed it) is not
recorded: the row stays live, so the start
result ends it without a wake (the tool result already says it ended), or,
if the start result says it runs, the next report ends it and wakes the
agent. Any end of a row whose `start_ack` is false (an assignment
change, the sweeper) writes `wake: "none"`: the start tool reports it.

Start-binding follow-up (not implemented in L4): before `start_succeeded`
accepts a result, bind it to the originating job claim and the runner's
credential tenure, Space assignment fence, and process instance. Keep this
separate from page cursor revisions and from `start_ack`.

Report times are shared through the database (`runner_task_reports`:
runner key, instance, time), written on every report that changed a row
and otherwise at most every 30 s. The sweeper takes the latest of that, its
own memory, its start time and the task's start, so a process whose
successor now receives the reports (the desktop and dev supervisor hand
over the socket) never marks tasks `runner_unreachable` because of it. The
sweeper stops once graceful shutdown begins.

`starting` rows whose start job failed are deleted (the agent got the
error; nothing else saw them). A `starting` row older than the job's lease
plus 60 s is deleted. If a lost start result had in fact started the process,
its next report is unknown → `stop`.

### 3.7 The desktop built-in runner (`crates/connector/src/desktop_tools/`)

- The shell spawning code in `shell.rs` (`platform::command`, `Tree`) is
  factored so tasks reuse it; `Tree` for tasks lives in the task table, not
  in a job's scope.
- The task table belongs to the runner record (server URL, account, runner
  id). **Reconnect** rotates the token for the same runner id: the claim loop
  restarts with the new token, the table and its tasks carry on, and reports
  under the new token have the same key and fence, so they are accepted. A
  new registration (new runner id) or Delete stops every task with
  `runner_shutdown` first.
- Sign-out, a server or account switch, and app exit call `stop_all`, which
  stops tasks gracefully and sends the last report.
- `hosted.rs` gains `post_tasks`. The claim body gains `platform` and
  `features`.
- Folder rules: a task's working directory is the Space's folder opened by
  `job_folder` at start (chosen or default), with the same checks; it is not
  rechecked afterwards (the process already runs there).
- On Windows the existing known limit applies: a process started just before
  job-object assignment can escape.

### 3.8 Paged full snapshots (`tasks_paged_v1`)

The v1 body cap and an unlimited task count cannot both be guaranteed in one
full report. Paging keeps the full-snapshot semantics without a total
task/page/byte limit. Every message is still at most `MAX_REPORT_BYTES`.
There is one open snapshot, one replay receipt and at most one completed
but unswept snapshot per logical runner. None requires an in-memory list of
all its tasks.

**Negotiation and session.** The authenticated claim's `runner` object adds
`"tasks_paged_v1"` to `features` alongside `"tasks_v1"`, and
`"task_paging":{"instance":"ri-…"}`. A supporting server offers paging with
`Metro-Tasks-Paging: <decimal epoch>` on a successful claim (job or no job)
with both features and a valid instance. The runner accepts an offer only
on a successful authenticated claim from the configured server, with
exactly one header value in canonical decimal form. Zero means no head
has ever been created for this key; an absent, duplicate or malformed
header is not an offer. The header is a CAS base, not a credential or a
reservation. A runner that takes the offer freezes it and switches off v1
reporting before opening. It never refreshes the CAS base to retry a
failed open, even if later claims have newer offers.

`POST /v1/runner/tasks/paged/open` with the same runner authentication:

```json
{"instance":"ri-0123456789abcdef","previous_epoch":0}
```

On `200`:

```json
{"epoch":81,"next":{"snapshot":1,"page":0},"sweep_pending":false}
```

Authenticate and recheck the live credential/tenure in the head
transaction, including on retries. Heads are keyed by the authenticated
logical runner (registered ID or dedicated Space ID), never a runner key
supplied in the body. Each successful new open allocates a fresh, strictly
increasing positive epoch for that head:

- Same active instance and CAS base equal to its epoch or original
  `opened_after`: return the current epoch and cursor; do not create or
  clear anything. This covers a lost open response and same-instance
  reconnect using a replacement token for the same logical key and tenure.
  Revoked old tokens still get `401`, even on replay. If an exact page body
  is outstanding, replay that body even when the resumed `open.next` is
  ahead of it: only the matching page ack frees it. Do not treat a token
  hash or a rotation counter as the session identity.
- Different instance and CAS base equal to the current head (or zero for
  the first open): supersede, with a new cursor and no receipt. The old
  instance cannot publish more pages. Incomplete marks from the old epoch
  confer no omission authority. Carry an already published pending sweep
  across the switch and drain it before accepting new pages.
- Otherwise, after successful authentication and the live-credential
  check, return `410` with exactly one `Metro-Tasks-Fence: superseded`
  header (paged stop-all for this local instance, not for its replacement),
  without updating liveness. A late retry carrying an obsolete base
  cannot reclaim the head. Serialize opens for one local instance and
  keep the original open bytes until acknowledged.
- A switch of logical runner/account/server is not a rotation: do not
  transfer an instance, open bytes, epoch or task table across it. Retiring
  the authenticated tenure (not ordinary same-key rotation) invalidates its
  epoch, advances the head to a tombstone with no instance, and never
  restores the zero CAS base for that key. Store only the current head;
  a deleted, never-reused runner/Space ID can drop its head.

Old servers never offer paging; old runners never opt in. Use the v1 path
only before opting in, and only with a complete report that fits. If v1's
bare list cannot fit, send no partial or misleading empty report and
surface the incompatibility; that is not a new task-count limit or a
local stop timer. Once paging is active for a key, v1 cannot reconcile or
refresh liveness. Both the v1 and paged report endpoints recheck the live
credential and tenure in the acceptance transaction before processing any
effect, including replay, liveness or mode selection. For an authenticated
v1 request under an active paged tenure return `405`. Re-enable v1 only
after atomically retiring that tenure **and** invalidating its credentials,
or under a genuinely fresh authenticated assignment that the previous
credential cannot represent. Detaching a Space and reattaching it to the
same registered runner isn't fresh, and ordinary rotation within the same
tenure preserves paging. Intentional rollback to an older server requires
retiring and revoking affected paged tenures **before** rolling the
server back, using existing revoke/reissue or fresh registration; no new
UI. If the negotiated paged endpoint itself disappears, `404`/`405`
retains the downgrade stop-all behavior; never fall back silently on that
instance.

**Report and control.** `POST /v1/runner/tasks/paged`:

```json
{"instance":"ri-0123456789abcdef","epoch":81,
 "page":{"position":{"snapshot":1,"page":0},"gen":0,"final":true,"tasks":[]}}
```

This is the startup page when the task table is empty. If paging is
negotiated after v1 was in use and the runner already holds tasks, its
first snapshot walks those tasks too. Omit `page` entirely for a control-only
exchange. `reads` is an optional array of v1 read answers at the request
root; it works with either form. There are at most 256 task entries and
four read answers per message, counted before rejecting bad entries; these
are batch sizes, not task limits. `tasks` is required on every page; only a
final page can be empty. Explicit null is not omission. Apply L1 per-entry
validation. Bad syntax or envelopes get `400`, oversized messages `413`;
both stop all as in v1. A stale epoch/instance gets the same authenticated,
marked `410` as a fenced open, without touching any task or liveness.
Runners honor `410` as stop-all only from the authenticated configured
origin on the negotiated endpoint with exactly one matching marker; a
bare, malformed or duplicate-marker `410` is retryable. Network errors
and `5xx` still retry; there is no lease.
Unknown additive fields are ignored. New required behavior needs a different
feature name and explicit negotiation.

Successful authenticated exchanges return `200`, including cursor conflicts
and sweep deferrals:

```json
{"progress":{"next":{"snapshot":2,"page":0},"sweep_pending":true,
             "disposition":{"kind":"ack","accepted":{"snapshot":1,"page":0}}},
 "orders":{"stop":[],"forget":[],"reads":[]}}
```

Other dispositions are `conflict`, `sweep_pending`, and `control` (no
`accepted`). `kind` must be a JSON string matching the exact literal.
Match an ack to the outstanding position **and** its expected
successor before advancing. Never infer acknowledgement from `next` alone.
Ignore callbacks from a superseded local transport before applying any
orders, liveness updates or progress (including callbacks from before a
same-instance Reconnect). A timeout, `5xx` or unusable `200` on the active
transport never advances the cursor or permits fallback: retain the exact
outstanding body. Apply independently valid orders even if progress is
missing, unrecognized or ambiguous. Duplicate recognized progress keys at
any level discard progress without discarding unambiguous orders. A
conflict leaves the page unacknowledged; query control at the normal cadence and surface
persistent divergence, rather than skipping ahead or changing the
outstanding page. Control/read delivery does not depend on the cursor.

- Start at snapshot 1, page 0; increment page for non-final pages, advance
  snapshot and reset page on final. The runner captures its local generation
  cutoff once, walks in bounded batches and keeps eligible records (or
  their terminal metadata) until enumerated. Later registrations are not
  eligible for this scan. Use actual encoded size (including escaped text);
  split a page or send reads separately **before** sending any of its bytes.
  Send each running task's current tail at least once per complete snapshot
  (including a known empty tail); split pages as needed rather than silently
  omitting it for the whole scan. A server restart can clear in-memory tails:
  tails are refreshed by the next newly accepted snapshot, not by repeating
  durable lifecycle effects. If a page ack is lost, retry the exact bytes;
  a replay can refill a missing in-memory tail only if the task is still
  current and no newer tail or terminal state has been recorded. The next
  complete snapshot refreshes it regardless. Keep exactly one outstanding
  page and its exact body until ack, including
  any piggybacked read answers. Pace pages and use backoff on failures; poll
  control at the normal report cadence even when the local table is empty,
  or wake on state change, not by repeatedly resending during a sweep.
- L4 hashes exact request bytes with SHA-256 before parsing. Bind the
  durable last-page receipt to authenticated head, epoch, position and
  digest. After auth, the same last position and digest is an ack replay
  (even during a sweep or across reboot); same position with a different
  digest, a gap or an older-than-last page is `conflict`. For an acceptable
  position, `gen` must equal the open snapshot's cutoff; starting a new
  snapshot must not regress `gen` within that epoch. Do not reapply
  durable page effects on replay. Recompute page-specific stop/forget orders against
  live fences on an ack replay; the first reply carrying them might be lost.
- Every current-head exchange may process read answers idempotently by
  pending read ID and refresh report liveness, independently of page
  acceptance. Select stop orders using a bounded rotating query over
  stopping rows, also including the page's immediate stop/forget orders
  (at most 512 IDs per list total). Apply stop before forget; retain the
  process/group or job handle until termination is confirmed, even if the
  task record is then forgotten. A forget order alone must not drop the
  only handle for a live process. Retain
  unanswered reads and repeat them fairly, at most four per response;
  discard duplicate answers. Replies use the bounded encoder before
  sending; `413` if mandatory stop orders cannot fit rather than a partial
  acknowledgement. The server never queries all orders into memory.

**Commit and sweep (L4).** Process each newly accepted page under one
bounded transaction. Persist the cursor, receipt, generation cutoff and
any seen markers with the accepted effects. Update only authorized,
assignment-fenced rows; mark them seen with `(epoch,snapshot)` after
validating the entry. Reject bad entries individually as in §3.6. Repeated
IDs on later pages do not clear a valid seen marker or repeat a terminal
effect. Unknown/foreign entries require no durable staging rows. Live
tails and explicit ends may be accepted before the final page. Store final
tails idempotently, including late tails for ended rows whose tail is null.

The final contiguous page publishes a durable completion
`(epoch,instance,snapshot,gen)` and a sweep cursor in the same transaction
as its ack. **Do not accept any new snapshot page while this completion
has an unfinished sweep**, even if a new instance has opened. The runner
may prepare a page, but `sweep_pending` means it has no server effects.
Control, explicit user/agent stops and read delivery remain available.
This serialization prevents later pages from overwriting the marks a
previous omission sweep still needs.

Sweep indexed candidates in bounded transactions, persisting the sweep
cursor with any lost transition, event and pending wake. Recheck the live
fence, active row state and registration eligibility in the transaction:
same-instance omissions require `reg_gen <= completed.gen` and no seen
mark for the completion; `runner_restarted` only applies to instances
older than the completed epoch, never a replacement opened afterward.
For pre-paging rows, the matching instance still uses its v1 registration
generation; a different pre-paging instance is older than the first epoch.
Bind start results to the originating accepted job claim, logical runner,
credential tenure and assignment fence; match the returned instance to
the epoch for that origin, never simply stamp a late result with the
epoch current at receipt. Never let a late result resurrect a terminal
row or insert an eligible row
behind the sweep cursor. If late registration of an already-started job
cannot be proven eligible at the cutoff, defer omission evaluation to the
next complete snapshot. The sweep cursor and done flag survive reboot;
finish the sweep before letting another page overwrite marks. Do not use
an open/partial snapshot to infer omissions or restart losses. The separate
two-minute `runner_unreachable` rule and owner decision §9 Q8 still apply.

**Integration gates (L2/L3/L4).** Run a snapshot larger than one message,
with Stop and read delivery during page submission and while sweeping.
Drop a final-page ack, restart the server mid-sweep, and reconnect the
runner: exact replay must acknowledge the page without repeating a lost
transition or wake. Verify that a post-cutoff start survives, a superseded
transport callback has no effect, and a same-tenure rotation preserves
paging while invalidating the old credential. Exercise both legacy
pairings and verify that neither a delayed v1 report nor a partial page
can reconcile omissions after paging activates.

### 3.9 Durable terminal receipts (paged and legacy)

A page ACK confirms cursor progress, not that an individual end reached
durable storage. An ACK may add `terminal_ids` **inside** its `disposition`:

```json
{"progress":{"next":{"snapshot":2,"page":0},"sweep_pending":true,
             "disposition":{"kind":"ack","accepted":{"snapshot":1,"page":0},
                            "terminal_ids":["tk-0123456789abcdef"]}},
 "orders":{"stop":[],"forget":[],"reads":[]}}
```

- At most `MAX_TERMINAL_IDS` (256) distinct valid task IDs. Only entries
  whose state was explicitly `ended` and whose final tail was supplied
  in the exact sent page can be confirmed. `tail: ""` supplies an empty
  final tail; null, an omitted tail, and a running tail do not qualify.
  The runner retains the sent task's registration generation along with
  its ID, and verifies the generation is still current before applying
  the receipt. A control reply, a wrong ACK position or successor, a
  stale transport callback, or a non-authenticated/non-`200` exchange
  cannot confirm a terminal.
- If the optional array is absent, malformed, oversized, duplicated as
  a field, contains duplicate or unsolicited IDs, or is in the wrong
  location or disposition, it confirms nothing. An invalid receipt
  alone does not invalidate cursor progress or independently valid
  Stop/read orders. `terminal_ids` is reserved throughout the reply:
  an occurrence at any other JSON object path (even null, in an
  extension or inside an array) invalidates a well-formed receipt at
  `progress.disposition.terminal_ids`. Only object keys count, not
  string values. Never release any terminal from an ambiguous ACK.
  Existing peers ignore the additive field.
- L4 includes an ID only after verifying the live credential, assignment
  fence and originating claim/instance/registration and committing or
  verifying the matching terminal outcome and exact confirmed final tail
  in the durable row. Apply the normal outcome normalization (including
  preserving a stop requester and the exit details). An unrelated
  server-imposed terminal state, mismatched outcome or final tail, or a
  provisional running tail is not proof. A matching terminal already
  committed by the start result can qualify after the same checks.
- Persist the original IDs with the exact-request digest and cursor in
  the page transaction. Replay returns those original IDs, including
  after reboot; don't infer new IDs from the current rows on replay. An
  unbound legacy claim or an end deferred before `start_ack` can be
  cursor-acknowledged but has no terminal receipt. The runner sends it
  again in a later snapshot after the origin can bind. Don't terminalize
  it early to issue a receipt, or send a second wake.
- L2/L3 keep owing the explicit terminal entry and its final tail across
  page ACKs and same-instance reconnects. Retry an outstanding page with
  its exact bytes; when it is cursor-acknowledged, keep unconfirmed
  entries eligible for the next snapshot. After the usual 30-minute
  full-output retention, an owed record can release its output ring
  after copying out its immutable terminal metadata and at most 4 KiB
  of final tail. Expiry of the ring is not permission to expire the
  owed record. After proof, ordinary retention and snapshot enumeration
  rules govern cleanup. Receipt durability is server-side; this does
  not add a runner terminal journal across a process/app restart.
- `stop` alone is not a receipt. An authoritative `forget` may clear
  the obligation, including for a permanently fenced or deleted origin,
  but neither expiry nor `forget` can drop the only live handle needed
  to complete a stop. Hold it until termination is confirmed.

**Legacy fallback.** A v1 `200` may add `terminal_ids` at the response
root, its only allowed path in v1; a nested occurrence invalidates the
optional receipt, not the orders. Validate it against the sent terminals
and their generations from the exact authenticated full report on the
still-current v1 transport.
Receipt validation does not change the existing v1 order parser.
The same origin, durable outcome and final-tail checks apply. Fit
mandatory Stop (and the existing v1 orders) first; fit a bounded prefix of
optional IDs in the remaining bytes. A server without receipts, on
either channel, can acknowledge progress but never releases the compact
owed record. If v1 cannot fit all owed tails at once, defer tails fairly;
an omitted tail earns no receipt. If even the full metadata list cannot
fit, report the existing v1 incompatibility, never send a partial v1
snapshot or silently retire ends to fit. There is no total task cap.

**Integration gates.** In both runners, force an end before the start
result binds, then ACK its first page without a receipt. Verify it and
its final tail (including empty) reappear after normal output expiry and
are released only by a later durable receipt or authoritative `forget`.
Exercise a lost ACK, same-instance reconnect and server reboot, and
verify exact replay gives the original IDs with no extra wake. Exercise
receipt-free peers, provisional tails, fenced and mismatched origins,
receipt/order size priority, and `forget` during a pending stop.

## 4. Waking the agent

### 4.1 Who and where

The woken run is in the room or thread where the task was started, with the
**agent that started it** (`agent_id`), **acting as the person who started
the original run** (`started_by`). At acceptance it rechecks, as every room
run does:

1. `started_by` is still a member who can read the room;
2. the agent still exists in the Space;
3. their model route resolves (an explicit per-turn model of the original
   run is **not** carried over; the order is the person's model for that
   agent in that Space, their default model in that Space, use-case routing,
   then their default chat connection; no fallback).

If any check fails, or the Space is at its run limit, the room gets one
visible `error` note and no run starts:

> Background task "dev server" ended, but @builder wasn't told: Alice is no
> longer a member of this Space. / the agent was deleted. / Alice's model
> connection can't be used here. / the Space is running too many agents.

The note gives no connection details. Nothing falls back to another person,
agent or connection.

### 4.2 No wake when the tool result already told the agent

- A task that ends before its start result returns: the result says so.
- A task stopped with `workspace_task_stop` that ends within the tool's wait:
  the result says so. If it ends later, it is delivered into the stopping run
  if that run is live; otherwise there is no wake. The agent asked for it.

In every other case each end wakes the agent once. That covers exits, stops
by a person, `runner_changed`, `runner_shutdown` and every `lost` reason.

### 4.3 Durable, claimed, at most once

```sql
CREATE TABLE IF NOT EXISTS pending_wakes (
    task_id       TEXT PRIMARY KEY NOT NULL,
    space_id      TEXT NOT NULL,
    room_id       TEXT NOT NULL,
    event_id      INTEGER NOT NULL,      -- its task_ended event
    user_id       TEXT NOT NULL,         -- started_by
    agent_id      TEXT NOT NULL,
    origin_run_id TEXT NOT NULL,
    claimed_by    TEXT,                  -- process epoch, as pending_targets
    created_at    INTEGER NOT NULL
);
```

- Written in the transaction that ends the task, claimed by this process
  (`state.decisions.epoch()`).
- A new run consumes its wake rows in the transaction that registers it and
  writes its `started` marker: `start_room_run_claimed` gains
  `Planned::Wake { task_ids }`, claiming with `DELETE … WHERE task_id IN (…)
  AND claimed_by = epoch`. It starts only if this process still holds every
  row. **Batching**: when a wake starts, it claims every pending wake for the
  same `(space, room, agent, user)` together. The trigger is the earliest
  `task_ended` event, and the others join the same turn. Several tasks ending
  together (for example a runner change) wake the agent once.
- **Startup**: before accepting requests, together with
  `decisions::resume`, claim every row (`UPDATE … RETURNING`). Rows older
  than one hour (`STALE_AFTER`) are dropped with a room note: "Metro
  restarted; @builder wasn't told this background task ended." The rest are
  started in `created_at` order. Graceful shutdown leaves rows for the next
  start; a drop guard on error or panic drops the row with the note, as
  `decisions::Watch` does.
- Deleting the Space, room or thread deletes the rows in the same
  transaction.

### 4.4 Delivery into a live run

`crate::task_wakes::Notices` is a registry keyed by **run id**, opened by
every Space room run that offers task tools (whatever its trigger), and
dropped when the run ends. It works like `steering::Inbox`:

- When a task ends and its `origin_run_id` (or, for a stop request, the
  stopping run) is running with an open notice inbox, the wake is offered
  there instead of starting a run.
- Before each model call the run takes its offers. In one transaction it
  rechecks the initiator's membership, claims the `pending_wakes` row and
  writes a `steered` marker (`activity.steered = <task_ended event id>`,
  never a message, history or indexed). The notice joins the model history
  as a Metro context turn (§5.4), after everything the model has seen.
- An offer not taken when the run ends is handed back, and the wake starts a
  run as in §4.3.

Note for L6 (from L4): an end with `stop_reason = agent` writes
`wake: "none"` and no `pending_wakes` row (L4 calls `wake_in` only for
`wake: "run"`). Delivering it into the stopping run when that run is still
live therefore comes from `TaskEnded.stop_by_run`, which every ending
transaction returns and `Tasks::announce` publishes after commit (with
`Tasks::ended()` and `subscribe_ended()`), not from `pending_wakes`. Every
caller of a function returning `EndedTasks` announces after commit.

### 4.5 Wake chains

There is **no wake-chain limit** (owner decision, §9 Q3). Every task end
that §4.2 doesn't exclude wakes the agent, including tasks started by a
wake run. The tasks note (§5.5) tells the agent not to restart a task
someone stopped unless asked, and any member can stop a looping task.

### 4.6 Tasks started in a personal Chat (0.7.5)

*In the source, not released.* See [folders-chat.md](folders-chat.md) for
scopes.

- **Workspace.** After explicit attachment, a Chat can start tasks without
  first finding a project folder. Tasks use its own default
  `spaces/<scope id>/` or its chosen folder. The runner's protected base
  keeps other assignments from choosing a path that overlaps the default;
  Docker mounts only the task's folder read-write. A stale or unusable
  choice fails instead of falling back.
- **Rows.** `runner_tasks.space_id` holds the Chat's scope id (`c-…`), and
  `room_id` holds the conversation: `main` or a Chat thread id. The column no
  longer references `spaces`.
- **End.** `task_ended` is a personal event in that conversation, written in
  the transaction that ends the task. Only the Chat's owner sees it.
- **Wake.** Its row goes into `chat_wakes`, not `pending_wakes`, whose event
  column references `space_events`.
- **Always its own turn.** §4.4 (delivery into a live run) doesn't apply. The
  wake waits in the conversation's normal turn line. Several pending ends
  there make one turn: the latest is its trigger, the earlier ones are in
  the conversation's task-end activity.
- **Claim, then remove.** The drain marks rows `dispatched`, which only stops
  one process from starting the same group twice. The row is deleted in the
  transaction that writes the turn's `started` marker. So a crash, a
  shutdown, or a turn that fails before that marker leaves it for the next
  start, which clears `dispatched`. A turn that can't start and says why, or
  one its owner stops before it starts, drops its wake.
- **Restart.** Wakes older than one hour are deleted with a note in the
  conversation.
- **Purge.** Deleting a Chat thread or clearing a conversation deletes its
  task rows in the same transaction. `chat_wakes` rows follow by foreign
  key, and a later end finds no task, so it writes no event and no wake.
- **Detach, replace, choose a folder or use the default again.** Each live
  task ends `runner_changed` in its own conversation; any wake goes there as
  well.

## 5. Server: storage, API, tools, events, prompt

### 5.1 Tasks table

```sql
CREATE TABLE IF NOT EXISTS runner_tasks (
    id             TEXT PRIMARY KEY NOT NULL,          -- tk-<16 hex>
    space_id       TEXT NOT NULL REFERENCES spaces (id),
    room_id        TEXT NOT NULL,                       -- room or thread it was started in
    started_by     TEXT NOT NULL,                       -- stable user id
    agent_id       TEXT NOT NULL,
    run_id         TEXT NOT NULL,
    label          TEXT,                                -- ≤ 60 printable chars, from the agent
    command        TEXT NOT NULL,                       -- ≤ 16 KiB
    runner_key     TEXT NOT NULL,                       -- runner:<id> | space:<sid>
    fence          INTEGER NOT NULL,                    -- spaces.runner_drop_before at start
    instance       TEXT,
    reg_gen        INTEGER,
    state          TEXT NOT NULL CHECK (state IN
                     ('starting','running','stopping','exited','stopped','lost')),
    exit_code      INTEGER,
    signal         INTEGER,
    stop_reason    TEXT,
    stop_by_user   TEXT,                                -- person who pressed Stop
    stop_by_run    TEXT,                                -- run whose tool stopped it
    output_bytes   INTEGER NOT NULL DEFAULT 0,
    final_tail     TEXT,
    created_at     INTEGER NOT NULL,
    started_at     INTEGER,
    ended_at       INTEGER
);
CREATE INDEX IF NOT EXISTS runner_tasks_space  ON runner_tasks (space_id, state, created_at);
CREATE INDEX IF NOT EXISTS runner_tasks_runner ON runner_tasks (runner_key, state);
```

Additive `init` like other modules. Hooks, each in its caller's
transaction:

| Event | Effect |
| --- | --- |
| Space deleted (`spaces.rs`) | delete its `runner_tasks`, `pending_wakes`, `runner_hosts` `space:<sid>`. No events and no wakes. The runner is told to stop at its next report, and a dedicated runner gets 401 and stops everything. |
| Room or thread deleted (`thread_deletion.rs`) | delete the tasks and wakes of every deleted room or thread. The runner stops them at its next report. No wake (the room is gone). |
| Assignment changed: detach, replace, revoke, runner deleted (the fence moves; `runners.rs`, `db.rs`) | running, starting and stopping tasks under the old fence → `stopped` / `runner_changed`, with `task_ended` events and wakes. The old runner is told to stop at its next report. |
| Token rotation (fence unchanged) | nothing. A standalone runner restarted with the new token is a new instance, so its tasks become `lost`/`runner_restarted`. The desktop Reconnect keeps its tasks (§3.7). |
| Member leaves or is removed | tasks keep running; any member can stop them; when one ends the room gets the visible note instead of a wake (§4.1). Decided, §9 Q1. |
| Ended-task retention | a sweeper deletes ended rows (and their final tail and any leftover wake row) after `ended_tasks_kept_days`; the list shows ended tasks for `ended_tasks_visible_hours`. Decided, §9 Q4. |

### 5.2 HTTP API (Space members; no admin bypass; outsiders and unknown ids 404)

- `GET /v1/spaces/{sid}/tasks?room_id=&state=running|ended|all&cursor=&limit=` →

  ```json
  {"runner": {"tasks": "supported", "online": true, "last_report_at": "…"},
   "counts": {"running": 2, "running_here": 1},
   "tasks": [{
     "id": "tk-…", "label": "dev server", "command": "npm run dev",
     "room_id": "r-…", "room_name": "web", "thread": false,
     "started_by": {"id": "alice", "name": "Alice", "member": true},
     "agent": {"id": "ag-…", "handle": "builder", "name": "Builder"},
     "run_id": "run-…",
     "state": "running", "runner_offline": false,
     "exit_code": null, "signal": null,
     "stop_reason": null, "stopped_by": null,
     "created_at": "…", "started_at": "…", "ended_at": null,
     "output_bytes": 12345, "tail": "…≤4 KiB…"
   }],
   "next_cursor": "…" | null}
  ```

  Live tasks (starting, running, stopping) first, newest first, then ended
  ones within the retention window, most recently ended first. `room_id`
  only orders the room's tasks first within each group; it never filters
  out others. There is no cap: the list is paged, `limit` tasks per page
  (default 50, 1–200), and `next_cursor` (opaque; null on the last page)
  passed back as `cursor` gives the next page, so every task is reachable.
  A cursor uses the first page's database revision: new tasks wait for
  a fresh traversal, and tasks ending between pages keep their original
  sort group but display their current state. Cursors are authenticated
  by this server process and bound to the Space, room and state filters.
  Start a fresh traversal after a restart. All pages honor the current
  visibility limit if it is stricter than the first page's. Deleted or
  purged records do not appear. `counts` are
  always the Space's totals (`running` counts running
  and stopping tasks), whatever the page. `tail` is the in-memory tail for live tasks (null
  after a server restart until the next report) and `final_tail` for ended
  ones.
- `POST /v1/spaces/{sid}/tasks/{tid}/stop` body `{}`: **any current member**
  (§6). `starting`/`running` → `stopping` with `stop_reason=person`,
  `stop_by_user`. Returns `202 {"state": "stopping"}`. `stopping` → `202`
  (idempotent). Ended → `409`. Unknown id or another Space's task → `404`.
- No output-paging endpoint for people (the tab shows the tail). The full
  output is for the agent tool (§5.3).
- `GET /v1/spaces/{sid}/capabilities`: platform and `tasks` support (§2.3).

None of these reads ever calls a model.

### 5.3 Agent tools

Allowlist entry: **`workspace.tasks`**. It is one entry, as `threads`
covers the thread tools, and it sits in catalogue order right after the
runner tools. It is in `default_tools()` for new agents.

**0.7.4 migration** `agent_task_tools_v074` (guarded in `metro_meta`, after
the 0.7.3 browser migration): add `workspace.tasks` to every readable saved
list that holds `workspace.shell`. A list without shell meant the owner
didn't want shell commands, and a task is one. It uses `add_to_saved_lists`,
keeps every entry, and leaves unreadable lists untouched.

Offered in Space room and thread runs only (never Chat or Pages) when **all**
hold: the agent allows `workspace.tasks`; the Space has a runner; that
runner's `runner_hosts.features` has `tasks_v1`. The shell policy is checked
at call time, as for `workspace.shell` (offered under `off`, refused when
called). If the agent allows it but the runner lacks the feature, the prompt
says so (§5.5) and nothing is offered.

| Model name | Parameters | Behaviour |
| --- | --- | --- |
| `workspace_task_start` | `command` (string, required, 1..=16 KiB), `label` (string, optional, ≤ 60 chars, e.g. "dev server") | Recorded as a `tool_call`; `crate::shell::authorize` with `ShellCall { background: true }`. The approval card shows "Background" (§7.5); the Decisions payload for `classify` is unchanged (command, Space name, trigger text). Then membership is checked again, the `starting` row is inserted, and the `workspace.task_start` job is queued with the approval's fence. The run clock pauses while waiting (as for shell). Result: "Started background task tk-… ("dev server"): `npm run dev`. It keeps running after this run until it exits or someone stops it. First output: …" or, if it already ended, its exit and output. |
| `workspace_task_list` | `state`: `running` (default) or `all` | Server-side, no runner job: tasks in this Space as compact lines (id, label, state, room, agent, started by, runtime, exit or stop reason, output size). |
| `workspace_task_output` | `task_id` (required), `offset` (integer ≥ 0, optional; default: the last `max_bytes`), `max_bytes` (1..=65536, default 16384) | A read order over the task channel (§3.4), waiting up to 10 s. Result: `from`, `to`, `total`, `dropped`, `state`, then the text in a `<task-output id=…>` block. If the runner no longer has it (ended and retention passed, or lost), it returns the stored `final_tail` and says so. |
| `workspace_task_stop` | `task_id` (required) | Any task of this Space (the run acts as its initiator, a member). Sets `stopping` with `stop_reason=agent`, `stop_by_run`, then waits up to 15 s for the end. Result: the final state, or "stop requested; still ending". |

Every call rechecks membership, the allowlist and the runner's assignment.
A `task_id` from another Space is "no such task". Tool results go through the
existing `tool_result` events and `max_tool_output_to_model` truncation.
For output reads, L5 passes those checks as the admission guard to
`tasks::read_output_checked`. The guard and the task lookup share the
order's transaction. A refusal queues nothing; the runner wait happens
after commit. Cancellation before publication vetoes admission, even
while the database worker is still running. Cancellation afterward
removes the pending order.

### 5.4 Events (activity only; never messages, model history or indexed)

New kind **`task_ended`** (`kind::TASK_ENDED`), author `system`, no activity
tag, in the room or thread where the task started. Text is JSON:

```json
{"task_id": "tk-…", "label": "dev server", "command": "npm run dev (≤ 2,000 chars)",
 "state": "stopped", "exit_code": null, "signal": null,
 "stop_reason": "person", "stopped_by": {"id": "bob", "name": "Bob"},
 "agent": {"id": "ag-…", "handle": "builder", "name": "Builder"},
 "started_by": {"id": "alice", "name": "Alice"},
 "runtime_ms": 734000, "output_bytes": 12345,
 "tail": "… ≤ 2 KiB …",
 "wake": "run" | "delivered" | "none" | "refused"}
```

`wake` is final when written only for `none` (§4.2). Otherwise it
starts as `run`, and the outcome is visible through the run's `started`
marker, the `steered` marker or the refusal note.

- Not unread or a notification: those count `message`/`agent` only.
- Not model history: `event_message` ignores unknown kinds.
- Not compacted or searched, for the same reason.

In a **wake run** the trigger event is rendered by a dedicated
`task_turn(events, key)`. The first part is Metro context JSON (`kind:
"task_ended"`, ids, label, state, reason, who stopped it, runtime, and
"started in run …"); the second is the untrusted tail in
`<task-output id=…>…</task-output>`. A batched wake has one context part per
task. A live delivery uses the same renderer. The `started` activity marker
of a wake run gains `woken_by: ["tk-…"]` (new optional `Activity` field), and
its `pick` stays empty. The run's `task` preview text is
"Background task "dev server" ended".

### 5.5 Prompt (one place, each rule once)

**Runner note** (Tools segment, part of `RUNNER`, only when the platform is
known; one sentence built from validated fields):

- host: "This Space's runner is Linux (Ubuntu 24.04.1 LTS, x86_64);
  workspace_shell runs /bin/sh."
- Windows: "This Space's runner is Windows (10.0.22631, x86_64);
  workspace_shell runs cmd.exe, so use Windows commands."
- docker: "This Space's runner runs commands in a Linux container with
  /bin/sh: workspace_shell has no network access, background tasks do."
  (If task tools aren't offered, the sentence ends after "no network
  access".)

**Tasks note** (Tools segment, only when task tools are offered):

> workspace_task_start runs a shell command in the background on the runner
> (dev servers, builds, watchers) under the same approval rules as
> workspace_shell and returns its id at once; it keeps running after this run
> until it exits or someone stops it. Check tasks with workspace_task_list and
> workspace_task_output and stop one with workspace_task_stop. When a task you
> started ends or is stopped, Metro tells you in a `task_ended` turn (here if
> this run is still going, otherwise in a new run in this room): it is not a
> person's message, so tell the room only what is useful to it, and don't
> restart a task someone stopped unless asked.

**Unsupported** (agent allows tasks, runner lacks `tasks_v1`): "This Space's
runner can't run background tasks (it needs Metro 0.7.4 or later)."

The **locked core** "who spoke" line for a wake run: "Metro started this run
because a background task ended; you act for Alice, who started the run that
started it." The METRO_NO_REPLY rule applies: no person asked, so a run may
complete without a message.

**Context breakdown**: `context_breakdown.rs` builds the room prompt through
`prompt::room`, so `RoomInput` gains `tasks: Tasks` (`Off | Offered |
Unsupported`) and `platform: Option<&Platform>`. The tools note, the runner
sentence and the four schemas then count in the existing *tools* segment. A
wake trigger counts as the turn. No new category.

### 5.6 Use-case routing

A wake run routes like any run started for that person. Use-case routing (if
they opted in) classifies the trigger's rendered text. Explicit per-turn
models are not carried over.

## 6. Who may do what

| Action | Who | Why |
| --- | --- | --- |
| Start | an agent run, as its initiator, under the runner's shell policy and approver | Same risk as `workspace.shell`; no new policy. |
| See tasks, output tail, runner OS | any current Space member | Tasks are Space resources on the Space's shared runner; tool output is already visible to members in the transcript. |
| **Stop** (button) | **any current Space member** | The owner asked for "a button to stop it". Stopping only ends something the Space already runs, never gives anyone new capability, and the agent is told who stopped it. No narrower rule was found to be needed: shell approvers decide what *runs*, not what may end. |
| Stop (tool) | any agent run in the Space, as its initiator | Same reasoning. |
| Admins | no bypass anywhere | AGENTS.md. |

Docs must say: a task runs with the runner user's access (other Spaces'
folders too unless sandboxed), it keeps running after the run, members see
its output, and anyone in the Space can stop it. With `METRO_SANDBOX=docker`,
**background tasks can reach the network** (the docker daemon's default
network: the internet, and the host's LAN and local services, as that
network allows) while `workspace.shell` cannot. A sandboxed task can
therefore send workspace contents anywhere it can reach, so the approver
choice matters as much as on an unsandboxed runner. Container hardening is
otherwise unchanged.

## 7. Desktop and web UI

UI/UX decisions (Opus 5.5). Feature components use semantic props only; any
new visual primitive lives in `src/ui/` and `theme/`.

### 7.1 Inspector tab: **Tasks**

- `InspectorTab` gains `"tasks"` (label **Tasks**, places `["space"]`, like
  Files), placed after Files: Context, Tools, Web, Files, **Tasks**, Usage,
  Runs. It is on by default (`DEFAULT_CONFIG.tabs.tasks = true`); saved
  configs without the key get the default (`readConfig` already does this).
- Layout (`features/inspector/TasksTab.tsx`):
  1. **Runner line** (pinned): presence dot, runner name, platform
     ("Linux · Ubuntu 24.04.1 LTS · x86_64 · /bin/sh"; docker adds "·
     container · tasks have network access").
  2. **Running here**: this room's or thread's live tasks.
  3. **Running elsewhere in this Space**: each with its room name and an
     **Open** action.
  4. **Ended**: a folded section ("Ended (5)") listing ended tasks within
     the retention window.
- **Task card** (`TaskCard` primitive in `src/ui/inspector.tsx`; props:
  `title`, `command`, `status {tone, label}`, `meta[]`, `tail`, `actions`):
  - Title: the label, or else the command's first line; the command in mono,
    clamped to two lines, full text in an expandable row.
  - Status badge:

    | State | Badge | Tone |
    | --- | --- | --- |
    | starting | Starting… | neutral |
    | running | Running | runner |
    | running and `runner_offline` | Runner offline | warning |
    | stopping | Stopping… | neutral |
    | exited 0 | Finished · exit 0 | success |
    | exited n | Failed · exit n | danger |
    | exited by signal | Ended · signal n | neutral |
    | stopped (person) | Stopped by Bob | neutral |
    | stopped (agent) | Stopped by @builder | neutral |
    | stopped (runner_changed) | Stopped · runner changed | warning |
    | stopped (runner_shutdown) | Stopped · runner shut down | warning |
    | lost (restarted / unreachable / lost) | Lost · runner restarted / stopped responding / no longer has it | warning |

  - Meta line: agent avatar and `@handle` · "started by Alice" (with "(left
    the Space)" when `member: false`) · `# room` (only in the Elsewhere
    section) · runtime ("12 min", "1 h 4 min"; seconds under a minute;
    updated once a minute while visible) · output size.
  - Output tail: `PreviewText` mono, last 6 lines with **Show more** (the
    whole ≤ 4 KiB tail) and "Output 1.2 MB in total". Running tasks show it
    open; ended ones folded.
  - Actions: **Stop** (destructive, compact, `busyLabel "Stopping…"`) for
    starting, running and stopping (disabled with "Stopping…" once
    requested); **Open** (another room); **Show run** (opens the starting run
    with `openRun`).
- **Stop needs no confirmation.** Run Stop has none, a stop is announced in
  the room, and the agent is told. It is undoable in practice: ask the agent
  to start it again. A `409` refreshes quietly. A `404` refreshes and
  announces "That task is gone." A network error shows an inline banner with
  Try again.
- Empty and unavailable states (`InspectorNote`):
  - no runner: "This Space has no runner." (the Tools tab says the same);
  - `tasks: unsupported`: "This Space's runner can't run background tasks.
    It needs Metro 0.7.4 or later.";
  - `unknown`: "Checking what this Space's runner supports…" (until the
    runner claims);
  - none: "No background tasks. Agents can start commands that keep
    running, like dev servers, builds or test watchers."
- Reads (`resource`): key `tasks:<sid>:<rid>`. While the tab is open,
  refresh every 3 s; plus a trigger on `task_ended` and `tool_result` events
  in the conversation (1.2 s); plus `returnMs` 30 s. Nothing while the app
  isn't in use (`lifecycle()`).
- Accessibility: each card is a labelled group ("Background task dev server,
  running 12 minutes, started by Alice"); Stop's label is "Stop background
  task dev server"; state changes are announced politely while the tab is
  visible.

### 7.2 Strip fact and toggle

- `StripFactKey` gains `"tasks"` (checklist label "Running tasks"), on by
  default, Spaces only (`STRIP_FACTS` gets a `places` field like `TABS`).
- Text: "1 task" / "3 tasks" / "No tasks". Narrow windows use the same
  words; the spoken label is "3 background tasks running". No `attention`
  styling (it stays the runs' signal), no dot.
- The fact is omitted when the Space has no runner or the runner doesn't
  support tasks.
- Count = the **Space's** running and stopping tasks (they share the
  runner). The tab splits here and elsewhere.
- Strip reads: once as the conversation opens, after events change (at most
  every 5 s, like `roomRuns`), after a run ends, and on return to the app.
  Never on a timer while minimized.
- The header `InspectorToggle` is unchanged (runs only).

### 7.3 Transcript

- `task_ended` renders as a compact system row (`transcriptRows.ts` →
  `TaskEndedRow` feature component using an existing activity primitive):
  icon `server`, "Background task **dev server** stopped by Bob · ran 12
  min" / "… failed · exit 1 · ran 4 min" / "… lost · the runner restarted",
  with a "Show output" disclosure (the ≤ 2 KiB tail, mono) and a **Show
  task** link that opens the Tasks tab on it. Tone as in the badge table.
  `eventKinds.toneForEvent` gets an explicit case (the regex would call it
  neutral).
- A wake run looks like any agent run. Its activity header reads "Woken by a
  background task" (from `started.woken_by`), linking to the `task_ended`
  row above it.
- A live delivery: the `steered` marker whose target is a `task_ended`
  event renders "Told @builder while it was working" under that row, not as
  a steered message.
- Refusal notes are ordinary `error` rows.
- Approval card (`shell_approval` with `background: true`): a **Background**
  chip and the line "Keeps running after this run until it exits or someone
  stops it." Same Approve/Deny.

### 7.4 Agent settings

The `workspace.tasks` toggle is under the existing runner tools group:
"**Background tasks**: Start shell commands that keep running after the run,
such as dev servers. Uses the runner's shell approval rules. Anyone in the
Space can stop them."

### 7.5 Runner OS display

- Space settings → Runner, Status row: "Laptop · Linux · Ubuntu 24.04.1 LTS
  · x86_64 · /bin/sh" (docker: "· runs in a container"). If not reported:
  "OS not reported (the runner is older than Metro 0.7.4)."
- Settings → Runners (personal and organization runner rows) and the
  built-in runner section: the same line. The built-in section may use the
  desktop's own platform before the server knows it.
- Inspector: Tasks tab runner line (§7.1) and the Tools tab's runner
  section.
- Desktop in-app update confirmation, when the built-in runner holds running
  tasks: "Updating restarts Metro and stops 2 background tasks." (§9, Q5).

### 7.6 Web app parity

Everything above is server-backed and works the same in the web app:
`src/platform.ts` needs no new gate. The built-in runner's own controls and
the update warning are desktop-only, as today.

### 7.7 Client API (`src/api/tasks.ts`, new)

`listTasks(sid, roomId, signal)` and `stopTask(sid, tid)`, with defensive
parsing like `api/inspector.ts`. `SpaceCapabilities.runner` gains
`platform` and `tasks`.

## 8. Docs, acceptance and tests

### 8.1 Docs (Opus 5.5)

- `docs/runner.md`, `docs/runners.md`: OS reporting; background tasks
  (lifetime, process tree, stop grace, docker without network, crash
  cleanup, Windows limits); the runner user's access; settings from §9.
- `docs/spaces.md`: the Tasks tab, who can stop, wakes, deletion and
  assignment changes, retention.
- `docs/messages.md`: `task_ended` rows and wake runs.
- `docs/settings.md`: the agent tool toggle, inspector tab and strip fact,
  the two retention settings, the composer's command control (§10) and the
  renamed shell modes.
- `docs/runner.md` and `docs/runners.md` also state that with the docker
  sandbox, background tasks can reach the network and `workspace.shell`
  can't, and that tasks have no count limit (memory is bounded per task).
- `docs/next-source.md`: "in the source, not released".
- `AGENTS.md`: a **Background tasks** rule block (states, who may stop, the
  wake rule, events never messages/history/indexed, the task channel, the
  401 rule), the 0.7.4 migration line in the allowlist list, and the runner
  OS rule.
- `docs/acceptance.md`: record each gate below when run.

### 8.2 Rust tests (in each lane)

- runner-ext: parse/validate bounds; `Platform::sanitize` drops injection
  characters.
- standalone runner: start returns at once; ring buffer bounds and offsets;
  stop kills the whole group (grandchild gone), TERM then KILL; the shell
  exit kills leftovers; env has no `METRO_`; a 401 stops all; shutdown sends
  `runner_shutdown`; state-file sweep kills only matching start times; docker
  args carry labels and keep the hardening.
- desktop runner: the same on Unix; `#[cfg(windows)]` job-object kill and
  `cmd.exe` tests (run by the existing Windows CI); Reconnect keeps tasks.
- server: report reconciliation (fence, foreign task, unknown, `gen` race,
  instance change, unreachable sweep, idempotent end); hooks (Space, room,
  thread deletion, detach, revoke); `pending_wakes` claim-once across a
  simulated restart; batching; stale drop; wake refusal notes; live delivery
  and hand-back; a wake-started task's end wakes again (no chain limit);
  the retention sweeper; docker task containers have network and shell
  containers don't; the 0.7.4 migration (with shell, without
  shell, unreadable); the stop API (member 202, outsider 404, ended 409);
  tools not offered without `tasks_v1`; prompt text; context breakdown.

### 8.3 End to end: `tests/e2e/tasks.py` (scripted model, real server and runner)

1. Capabilities report `platform.os == "linux"` and `tasks: supported`; the
   prompt sent to the scripted model contains "This Space's runner is Linux".
2. A stub 0.7.3-style claimer (no `features`) on another Space: the task
   tools are absent and the unsupported sentence is present.
3. Start `echo ready; sleep 300` under `approve`; approve via API; the tool
   returns at once with the tail "ready"; `GET /tasks` shows 1 running; no
   `METRO_RUNNER_TOKEN` in its environment (`env` dumped by a second task).
4. A non-starter member stops it via API → the process group is gone (pid
   file) → `task_ended` with `stopped_by` → a wake run as the starter with
   the same agent; the scripted model sees the `task_ended` context; an agent
   reply posts.
5. `sh -c 'sleep 1; exit 3'`: wake with exit 3 and the tail;
   `workspace_task_output` returns the full text.
6. Live delivery: start `sleep 2`, then the same run calls `workspace_shell
   sleep 5`; at the next model call the `task_ended` context arrives; there
   is a `steered` marker and no second run.
7. `kill -9` the runner, start a new one → `lost`/`runner_restarted` → wake;
   the sweep killed the orphan group.
8. The starter is removed, then a task ends → room note "…wasn't told: Alice
   is no longer a member…", no run.
9. Detach the runner → `stopped`/`runner_changed` + one batched wake for two
   tasks.
10. Delete the thread holding a task → the runner kills it; no event, no
    wake.
11. Wake again: a task started by a wake run ends → it wakes again (no
    chain limit).
12. Agent `workspace_task_stop` within the wait → no wake.

Add `tasks.py` to `ci.yml` beside `shell.py`. `webapp.browser-test.mjs`
gains: open the Tasks tab, see a running task, press Stop, see "Stopped by".

`tests/e2e/shell.py` gains the composer control (§10): the Space owner sets
Deny all through `PUT …/shell-mode` → `shell_mode_changed` in that room → a
`workspace_shell` call is refused; a member's PUT gets 403; a stale
`policy_revision` gets 409; switching to Allow all leaves a pending approval
pending. A docker-mode network check (task reaches a local HTTP fixture,
shell can't) runs only in the existing docker CI segment.

### 8.4 Acceptance gates (record in `docs/acceptance.md`)

- CI: all Rust tests, `tasks.py`, the browser test, Windows native unit
  tests for the job-object paths.
- Manual (not claimed until recorded): the desktop built-in runner on Linux
  with a real dev server, Stop, a wake; macOS and Windows are listed
  **unverified** until a person runs them; crash cleanup on macOS.

## 9. Owner decisions (were open questions)

All decided by the owner; nothing here is open.

1. **A member leaves or is removed:** their tasks keep running and are
   listed with "(left the Space)". Any member can stop them. When one ends,
   the room gets the visible "…wasn't told: … no longer a member" note
   instead of a wake.
2. **Running-task limit: none.** There's no per-Space setting and no
   runner-side count or memory guard. Memory is bounded per task (1 MiB ring,
   4 KiB tail), so no separate safety limit is needed. Docs say total memory
   grows with the number of tasks.
3. **Wake chains: no limit.** There's no setting and no stop-waking note
   (§4.5).
4. **Ended tasks:** shown for 24 h, deleted after 7 days. These are two org
   admin settings in `/v1/admin/settings` and `/admin`:
   `ended_tasks_visible_hours` (default 24, range 1–168) and
   `ended_tasks_kept_days` (default 7, range 1–90).
5. **Runner updates:** warn "Updating stops N background tasks", then
   update. That's the desktop in-app update confirmation and the Runner
   settings update action for a standalone runner. The runner stops tasks
   gracefully (`runner_shutdown`, which wakes the agent). A self-update the
   runner starts on its own waits for nothing.
   For a registered runner, Settings → Runners refreshes `GET /v1/runners`
   before confirmation. A runner row has `running_tasks` (a nonnegative
   integer, including zero) only for its personal owner or an org admin
   managing an organization runner. Missing means unavailable, not zero.
   It counts server-known tasks with a bound instance in `running` or
   `stopping` across that runner's current Space assignments and fences,
   matching the built-in warning's count of processes that have not ended.
   Unconfirmed starts and terminal tasks are excluded. Token rotation
   preserves the logical runner; old assignment fences do not count.
   No Space or task details are returned. The count is advisory, not an
   update precondition or guarantee about how many tasks will stop.
6. **Docker sandbox: background tasks get network access**, and
   `workspace.shell` keeps `--network=none` (§3.2, §5.5, §6). Docs and the
   security notes say so.
7. **Lost timeout:** fixed at 2 minutes (`LOST_AFTER`), not a setting.
8. **No supervision lease:** background tasks keep running while the runner
   can't reach the server; there is no timer on the runner that stops them.
   Once it reconnects, any Stop or credential refusal takes effect (stop-all
   on `401`, `404`/`405`, `400`/`413`/`422`, as in §3.4). Accepted risk:
   during an outage nobody can stop a task from Metro (only on the runner's
   machine), and revoking or rotating away a runner token, removing the
   runner or deleting the Space only stops its tasks once the runner
   reconnects. The server still marks them `lost` / `runner_unreachable`
   after `LOST_AFTER` (2 minutes) and wakes the agent (§3.6, §4), so the
   room learns of it; if the runner reconnects still holding them, it is
   told to stop them. Docs (L9: `docs/runner.md`, `docs/runners.md`,
   `docs/spaces.md`) must state this behaviour and the risk.

## 10. Composer control for the Space's command policy

### 10.1 The request, as scenarios

The owner asked for "a control on the chat box (composer) to control the
Space runner's Allow All, Ask for All, Classifier, or Deny All for tools".
This is the Space's **effective shell policy mode** (`shell_mode`: allow,
approve, classify, off), which gates `workspace.shell` and, from 0.7.4,
`workspace_task_start`. Scenarios:

1. The Space owner, whose Space has a dedicated runner, opens the control
   in `#web`'s composer and picks **Deny all**. From now on agent commands
   in every room are refused. A row in `#web` says "Alice set agent commands
   to Deny all".
2. Alice owns her desktop's built-in runner, attached to her Space and one
   other. She picks **Allow all**. The control shows **Ask every time** with
   a warning, because Allow all works only while the built-in runner serves
   exactly one Space.
3. Bob, a member, opens the control. He sees the current mode, the options
   disabled and "Only Alice (the runner's owner) can change this."
4. An organization runner: **Decisions checks** is shown disabled with
   "Organization runners can't use Decisions checks."

### 10.2 Placement and look (UI decision)

- **Where:** in the composer's control row, beside the model picker
  trigger, in **Space rooms, threads and reply-thread panes only**; never
  personal Chat, Chat threads, DMs or Pages. It shows only when the Space has
  a runner and the server reports `policy_revision` (§10.5). Otherwise it is
  hidden: an old server, or no runner, where there is nothing to govern.
- **Trigger:** a compact chip with the `server` icon and the **effective**
  mode's short label: "Ask every time", "Allow all", "Decisions checks",
  "Deny all". Tones: Deny all neutral, Ask neutral, Decisions neutral, Allow
  all warning (commands run unattended). A downgraded mode shows the
  effective label with a small warning dot. Accessible name: "Agent
  commands: Ask every time. Change for this Space" (or "… Only Alice can
  change this"). Tooltip: "Agent commands on this Space's runner".
- **Menu** (an anchored popover, the same pattern as the model picker):
  title "Agent commands", subtitle "Shell commands and background tasks on
  <runner name>, for everyone in this Space". Then a radio list:

  | Mode | Label | Detail |
  | --- | --- | --- |
  | allow | **Allow all** | Commands run without asking. |
  | approve | **Ask every time** | Each command waits for an approver. |
  | classify | **Decisions checks** | Decisions checks each command on <the runner owner's / the Space owner's> connection. Flagged or unclear ones wait for an approver. |
  | off | **Deny all** | Agents can't run commands. |

  For a registered runner with a per-Space override there is one more item
  first: **Use runner default (Ask every time)**, which clears the mode
  override. The override's approver, if any, stays.

  Footer, two caption lines: "Approver: Space owner · change in Space
  settings → Runner" (a link that opens it) and "Waiting approvals stay
  until someone decides them."
- **The same words everywhere:** `features/shellPolicy/copy.ts` `MODE_LABEL`
  becomes Allow all / Ask every time / Decisions checks / Deny all, and
  `MODE_HELP` matches the table, so Settings and the composer use one
  vocabulary. (It is currently Always allow / Ask every time / Ask when
  Decisions flags it / Off.)
- **Downgrade:** under the list, from `downgraded_reason`, the existing
  `downgradeText`: "A built-in runner allows commands only while it serves
  exactly one Space, so each command asks." An organization runner's
  Decisions checks item is disabled with `CLASSIFY_UNAVAILABLE`. The server
  refuses to save classify there (unchanged).
- **Read-only** (everyone who can't change it): the same menu with every
  item disabled, the current one marked, and a note naming who can change it:
  "Only the Space owner (Alice) can change this.", "Only Carol, the runner's
  owner, can change this." or "Only organization admins can change this."
- **Saving:** picking an item saves at once (no extra button). The chip
  shows a busy state, then the new effective mode. Errors show inline in the
  menu: a 409 says "The runner or its policy changed. Here's the current
  setting." and reloads; 403 and 404 say what they say and reload. Keyboard:
  arrow keys move, Enter or Space picks, Escape closes; the chip is a focus
  stop.
- **Web app:** the same; nothing is platform-gated.

### 10.3 Who can change it (unchanged rights, no bypass)

Exactly the people who can change it today:

- **dedicated runner:** the Space owner (`space_shell_policy`);
- **personal registered runner** (including the built-in one): its owner,
  through the per-Space override (`runner_space_shell`), and only while they
  are a Space member (the composer is inside the Space);
- **organization runner:** any org admin who is a member of the Space, as
  the per-Space override. Admins get no bypass into Spaces they aren't in.

The runner's *default* policy and the approver are not editable here; they
stay in Settings → Runners and Space settings → Runner.

### 10.4 Pending approvals and running work when switching

**A switch never decides waiting approvals.** Switching to Allow all
doesn't approve them, and switching to Deny all doesn't deny them. Each
waiting card stays until an eligible approver decides it or it expires.
Reasons: an approval is an explicit decision by a person who may not be the
person switching modes (with approver `members`); a mode change applies to
the next command, as it does in Settings today; and auto-approving would
run, without review, a command that was shown as needing approval.
The menu footer says so. Running shell jobs and background tasks are
unaffected. The new mode applies to each `workspace.shell` and
`workspace_task_start` call from then on.

### 10.5 API (server change, small)

- `GET /v1/spaces/{sid}/runner` (members): the existing `shell` object gains
  - `can_change`: whether the caller can change the mode here, computed with
    the rules above;
  - `changer`: `{"kind": "space_owner" | "runner_owner" | "org_admins",
    "name": "Alice" | null}`. The name is given only for the Space owner or a
    personal runner's owner, as members already see owners;
  - `policy_revision`: an opaque string covering the assignment fence
    (`runner_drop_before`), the runner id and the policy row's `updated_at`;
  - `has_override` (registered runners) and `runner_default_mode`.
- **New** `PUT /v1/spaces/{sid}/shell-mode`, body
  `{"mode": "allow" | "approve" | "classify" | "off" | "inherit",
  "room_id": "r-…", "policy_revision": "…"}` (`deny_unknown_fields`):
  - Outsiders and unknown ids get 404. Not allowed gets 403 ("Only … can
    change this"). No runner, or `inherit` on a dedicated runner, gets 409.
    A stale `policy_revision` gets 409, nothing is written, and the response
    carries the current view. `classify` on an organization runner gets 400
    (the existing refusal).
  - One immediate transaction rechecks membership and rights, compares the
    revision, writes the dedicated policy or the registered per-Space
    override (keeping the stored approver; `inherit` sets the mode to NULL
    and deletes the row if both columns are NULL), and appends the marker
    below.
  - `room_id` must be a room or thread of the Space the caller can read.
  - It returns the new `shell` view.
- Existing endpoints are unchanged; Settings keeps using them. There is no
  new bypass: the new route reuses `policy_in`, `managed_runner`-equivalent
  checks and `refuse_org_classify`.

### 10.6 Visible change

The new event kind **`shell_mode_changed`**, author `system`, is written in
the room or thread where the change was made, in the same transaction.
Text JSON: `{"from": "approve", "to": "off", "effective": "off",
"downgraded_reason": null, "by": {"id", "name"}, "runner_name"}`. It is an
activity marker, never a message, model history or indexed, and not unread.
It renders as a system row: "Alice set agent commands to **Deny all**" plus,
when downgraded, "(works as Ask every time: …)". Changes made in Settings
don't post a marker (there's no room context), as today.

### 10.7 Tests

- server unit: the rights matrix (dedicated owner and member; personal
  runner owner, member, non-member admin; organization admin member and
  non-admin); the revision race; inherit; classify refused on organization
  runners; the downgraded view; the marker written once in the given room;
  pending approvals untouched by a switch.
- desktop: the chip is hidden in Chat and DMs and without a runner;
  read-only copy; downgraded display; 409 reload; keyboard.
- e2e: §8.3 (`shell.py` additions) and the browser test (the chip in a
  room, the menu, saving).

## 11. Lanes

Every lane works through OpenChamber subagents. Reviews: Opus 5.5, then
Astra 6.2, per lane, and again for the integrated branch. Only the
orchestrator merges. Everything stays on `feat/metro-help-docs` (one PR
together with the Metro docs tools). A file shared between lanes is owned by
one lane at a time and handed over when that lane merges (marked *then*).

| Lane | Scope and files owned | Depends on | Model |
| --- | --- | --- | --- |
| **L1 Wire contract** | `crates/runner-ext/src/tasks.rs` (new), `runner-ext/src/lib.rs`: types, bounds, `Platform::sanitize`, parse/validate, tests | none | Opus 5.5 (validation of untrusted input) |
| **L2 Standalone runner** | `crates/runner/src/{tasks.rs (new), exec.rs (task containers with network; `Mount.network`), tools.rs, runner.rs, client.rs, update.rs (claim body: platform, features; graceful stop before self-update), lib.rs, main.rs}`; state file and docker sweep; tests | L1 | Opus 5.5 |
| **L3 Desktop built-in runner** | `crates/connector/src/desktop_tools/{tasks.rs (new), shell.rs (factor platform), runner.rs, hosted.rs}`; platform detection (macOS sysctl, Windows RtlGetVersion); Windows and macOS tests | L1 | Opus 5.5 |
| **L4 Server tasks core** | `crates/server/src/tasks.rs` (new: tables, report endpoint, reconciliation, lost sweeper, list/stop API, in-memory tails, read orders, retention sweeper), `admin_settings.rs` (the two retention settings), `updates.rs` (parse platform/features), `runner_caps.rs` (`runner_hosts`, capability view), hooks in `spaces.rs`, `thread_deletion.rs`, `runners.rs`, `db.rs` (assignment changes), `lib.rs` (router, state) *then L6*; tests | L1 | Opus 5.5 |
| **L5 Server agent integration** | `crates/server/src/{tools.rs, agent.rs (runner binding, offering) then L6, shell.rs (background flag) then L10, prompt.rs (runner OS sentence with the docker network wording, tasks note) then L6, context_breakdown.rs, space_agents.rs (entry, default, 0.7.4 migration), db.rs (migration call; after L4)}`; tests | L4 | Opus 5.5 (approvals and prompt) |
| **L6 Server wakes** | `crates/server/src/task_wakes.rs` (new: `pending_wakes`, resume, batching, notices registry, refusal notes), `agent.rs` (`Planned::Wake`, `task_turn`, notice hook), `db.rs` `Activity.woken_by`, `prompt.rs` core "who spoke", `decisions.rs` (startup ordering only), `main.rs`/`lib.rs` startup call; tests | L4, L5 | Opus 5.5 |
| **L10 Server command-mode control** | `crates/server/src/shell.rs` (view fields `can_change`, `changer`, `policy_revision`, `has_override`, `runner_default_mode`; `PUT /v1/spaces/{sid}/shell-mode`; the marker), `runners.rs` (`get_space_runner` passes the caller), `db.rs` (`kind::SHELL_MODE_CHANGED`); tests | L5 (`shell.rs` handoff) | Opus 5.5 (authorization) |
| **L7a Desktop Tasks UI** | `apps/desktop/src/api/tasks.ts` (new), `api/inspector.ts` (platform/tasks fields), `features/inspector/{TasksTab.tsx (new), Inspector.tsx, state.ts}`, tests | L4 API frozen | Sonnet 5.5 (medium) |
| **L7b UI primitives** | `apps/desktop/src/ui/inspector.tsx` (`TaskCard`), `src/ui/composerPolicyTrigger.tsx` (new chip and menu primitive for L7d), `src/ui/index.ts`, `theme/` tokens if any, fixtures | none (props agreed in §7.1 and §10.2) | Sonnet 5.5 |
| **L7c Transcript and settings UI** | `features/transcriptRows.ts`, `features/eventKinds.ts`, `features/activity/*` (task row, woken-by header, steered-to-task, the `shell_mode_changed` row), the shell approval card, `features/space/SpaceManagementPages.tsx`, `RunnersSettings.tsx`, `installedRunner/InstalledRunnerSection.tsx`, agent tool copy (`toolInfo`), update warning copy | L4, L6, L10 event shapes | Sonnet 5.5 for the transcript rows; Sol 6.2 for OS rows and copy |
| **L7d Composer command control** | `features/shellPolicy/{ComposerShellControl.tsx (new), runnerShellState.ts, copy.ts (one vocabulary)}`, `api/shell.ts` (new fields, `setShellMode`), the mount point in the Space composer (`features/composerModels/index.tsx` row or the Space composer, whichever renders the control row), tests | L10 API, L7b primitive | Sonnet 5.5 (medium: state, permissions, 409 handling); the `copy.ts` rename can go to Sol 6.2 |
| **L8 End to end** | `tests/e2e/tasks.py` (new), `tests/e2e/shell.py` (composer API scenarios), `smoke.py` helpers if needed, `.github/workflows/ci.yml` step, `tests/e2e/webapp.browser-test.mjs` additions (Tasks tab, composer chip) | L2, L4–L7d, L10 | Sol 6.2 |
| **L9 Docs** | `docs/*.md` listed in §8.1, `AGENTS.md` (background tasks rules, docker network rule, 0.7.4 migration, composer control and `shell_mode_changed`), `docs/acceptance.md` records | behaviour merged | Opus 5.5 |

Order: L1 → (L2, L3, L4, L7b in parallel) → L5 → (L6, L10) → (L7a, L7c,
L7d) → L8 → L9. L7a and L7d can start against the §5.2 and §10.5 shapes
with fixtures before their server lanes merge.
