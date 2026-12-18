# Runner

`metro-runner` polls the server over outbound HTTP (`/v1/runner/claim`),
authenticates with `METRO_RUNNER_TOKEN`, runs each claimed job against one
workspace directory, and posts the result back. It needs no inbound port.

The token decides what the runner serves, and the server has no runner
settings. There are two kinds of token. See [runners.md](runners.md) for who
manages each kind, and for a Docker setup with the published image.

- **Dedicated:** the Space's own runner token, issued by its owner (see
  [spaces.md](spaces.md#runner-pairing)). The runner serves every room and
  thread in that one Space, and its tools work on `METRO_WORKSPACE` itself.
- **Registered** (starts with `metro_rt_v2_`): a named personal or
  organization runner. It serves each Space it's attached to, and nothing
  else. `METRO_WORKSPACE` is a writable base, and each Space gets its own
  root at `METRO_WORKSPACE/spaces/<sid>/`. It speaks runner protocol 2, and the
  server refuses a registered credential from an older runner with `426`.

**Since Metro 0.7.5:** each Space can use a
[chosen folder](#chosen-folders) instead of the default one, on either kind
of runner. A registered runner can also serve a person's
[Chat](spaces.md#a-runner-for-your-chat).

**Sandboxing is opt-in.** By default (`METRO_SANDBOX=none`), a dedicated
runner runs the check and MCP commands with its own privileges on its host.
Set `METRO_SANDBOX=docker` to run them in a locked-down container instead; see
[Docker sandbox](#docker-sandbox-opt-in-fails-closed). A registered runner
never runs them on the host, because they could read other Spaces' roots.
With `METRO_SANDBOX=none`, `workspace.check` and the MCP tools return an
error. With `docker`, they run in a container that mounts only the claiming
Space's root.

`workspace.shell` (since 0.6.3) is different: it runs on
every runner, dedicated or registered, with or without the sandbox, and the
server's [shell policy](#shell-commands) decides
whether a command may run.

Running the runner itself in a container (the `runner` image) is packaging,
not this sandbox. That image has no Docker access, so it always uses
`METRO_SANDBOX=none`.

**Requirements:** Linux ≥ 5.6. File access uses
`openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)`. On older kernels the
runner fails at startup, and it never falls back to weaker path checks.
Containers use the host kernel, so this applies to them too.

## Tools

| Tool | Behaviour | Limit |
| --- | --- | --- |
| `workspace.list` | Lists a directory beneath the workspace | 2000 entries |
| `workspace.read` | Reads a UTF-8 text file beneath the workspace | 1 MiB (truncated beyond) |
| `workspace.check` | Runs `METRO_CHECK_ARGV`; reports an error if unset | [Time limits](#time-limits), output capped |
| MCP tools | From the stdio server in `METRO_MCP_ARGV`, if set | [Time limits](#time-limits) |
| `workspace.write` | Creates or replaces one UTF-8 text file beneath the workspace (since 0.6.3) | 1 MiB |
| `workspace.shell` | Runs one command through the shell in the workspace (since 0.6.3) | Command at most 16 KiB; 120 s default, 600 s max; 64 KiB per output stream |

`workspace.write` uses the same path rules as read: the path is relative to
the Space's root, and absolute paths, `..` and symlinks anywhere in the path
are refused. It creates missing parent folders (mode 755), replaces the file
atomically, and never writes through a hard link. It never needs approval.

*Since Metro 0.7.5.* A runner that announces `files_v1`
in its claim's `features` (both `metro-runner` and the desktop's built-in
runner do) also implements what the Files tab needs:

- `workspace.list` entries carry `modified`, seconds since the Unix epoch.
- `workspace.write` takes an optional `expected_sha256` (lowercase hex
  SHA-256 of the bytes the writer opened). If the target is missing, or its
  bytes hash differently, nothing is written and no folder is created: the
  job fails with a message holding `[metro:file_changed]`, which the server
  turns into a `409 file_changed`. The hash is checked through the same
  jailed handle, and the file's identity, size and time are looked at again
  just before the replacing rename, so a file changed in between is a
  conflict too; what remains is the instant between that last look and the
  rename. Agents never send it (the tool's arguments don't include it).

Both tools are in the agents' default tool list: new agents, and agents
created without an explicit list, get them. In 0.6.3, agents created
before it keep their saved list and don't gain them; a Space owner adds
`workspace.write` and `workspace.shell` to their tool list.

In 0.6.4, a one-time startup migration adds whichever of
`workspace.write` and `workspace.shell` is missing to every saved
agent list that holds all five earlier
default runner tools (`workspace.list`, `workspace.read`,
`workspace.check`, `workspace.mcp_list` and `workspace.mcp`). A list
missing any of the five is left as it is, and its owner adds the tools.
The migration changes only the lists: the runner, sandbox and shell
gating are unchanged. Shell commands
still follow the [shell policy](#shell-policy), which asks every time by
default.

## Environment

The runner validates every setting at startup and refuses to start on any
invalid or contradictory value. Empty values count as unset.

| Variable | Default | Notes |
| --- | --- | --- |
| `METRO_RUNNER_TOKEN` | **required** | A dedicated Space token, or a registered runner credential (`metro_rt_v2_…`) |
| `METRO_WORKSPACE` | the current directory (since 0.6.3; required in 0.6.2) | An existing directory, canonicalized at startup. Registered runners need it writable, and refuse `/`. Unset, the runner refuses a current directory of `/`. The runner image sets `/workspace`. |
| `METRO_SERVER_URL` | `http://127.0.0.1:8787` | Set it explicitly for any runner that isn't on the server's machine. Plain `http://` is allowed only for loopback hosts. |
| `METRO_ALLOW_INSECURE_HTTP` | `0` | Accepted for compatibility; not needed in 0.5.0. The runner warns on plain HTTP outside loopback and recognized Tailscale hosts. Prefer HTTPS or an SSH forward. |
| `METRO_POLL_INTERVAL_MS` | `1000` | 50 – 600000 |
| `METRO_HTTP_TIMEOUT_SECS` | `30` | See [Time limits](#time-limits) |
| `METRO_CHECK_ARGV` | unset (no check) | JSON argv |
| `METRO_CHECK_TIMEOUT_SECS` | `90` | See [Time limits](#time-limits) |
| `METRO_MCP_ARGV` | unset (no MCP) | JSON argv |
| `METRO_MCP_TIMEOUT_SECS` | `90` | See [Time limits](#time-limits) |
| `METRO_RUNNER_CONFIG` | see [MCP servers and skills](#mcp-servers-and-skills) | Since 0.7.0. Since 0.7.5, also [`folder_roots`](#limit-the-choice-folder_roots) and [`chat_unsandboxed_shell`](#chat-on-an-organization-runner) |
| `METRO_SANDBOX` | `none` | `none` or `docker` |
| `METRO_SANDBOX_IMAGE` | — | Required for `docker`; must be pinned by digest |
| `METRO_SANDBOX_MEMORY` | `1g` | Memory and swap limit |
| `METRO_SANDBOX_CPUS` | `1` | |
| `METRO_SANDBOX_PIDS` | `256` | 8 – 65536 |
| `METRO_SANDBOX_USER` | `65534:65534` | Numeric, non-root `uid:gid` |
| `METRO_SANDBOX_TMPFS_SIZE` | `256m` | Size of `/tmp` in the sandbox |
| `METRO_DOCKER_BIN` | `docker` | Docker CLI to call |

Setting any `METRO_SANDBOX_*` value while `METRO_SANDBOX` isn't `docker` is a
startup error. The runner refuses rather than run on the host by surprise.

## Operator-defined argv

`METRO_CHECK_ARGV` and `METRO_MCP_ARGV` are **JSON arrays of strings**. The
first element is the executable. The runner executes them directly (`execve`),
never through a shell, with a cleared environment that keeps only a small
allowlist (`PATH`, `HOME`, `LANG`, …). Secrets such as the runner token are not
passed. The agent can trigger these commands but can't change them.

```sh
export METRO_CHECK_ARGV='["./check.sh"]'
export METRO_MCP_ARGV='["/usr/local/bin/my-mcp-server","--stdio"]'
```

## MCP servers and skills

Runners and the desktop app have these since Metro 0.7.0.

**Runner config file.** A runner can have several named MCP servers and a
skills folder, in a JSON file:

```json
{
  "mcp_servers": {
    "github": {"argv": ["github-mcp-server", "stdio"], "timeout_secs": 60,
               "env": {"LOG_LEVEL": "info"}},
    "notes":  {"argv": ["/usr/local/bin/notes-mcp"]}
  },
  "skills_dir": "/srv/metro/skills"
}
```

- Where it is: `METRO_RUNNER_CONFIG` (an absolute path). Unset, a registered
  runner reads `METRO_WORKSPACE/metro-runner.json` if it exists, and a
  dedicated runner reads none, because its workspace is the folder agents can
  write. The file, and the skills folder, must be outside the Space
  workspace(s) (for a registered runner, outside `METRO_WORKSPACE/spaces/`).
  It's read at startup: restart the runner after editing it. The skills
  folder is scanned again every minute. Make the file and the skills folder
  read-only for the runner's user (for example owned by root, mode 644 and
  755): `workspace.shell`, unsandboxed, runs as that user and could otherwise
  rewrite them, and MCP servers added that way would start after the next
  restart without anyone approving them.
- Names are 1 to 40 characters of `a-z`, `0-9`, `-` and `_`; at most 16
  servers. `argv` follows the [argv rules](#operator-defined-argv) (never a
  shell). `timeout_secs` defaults to `METRO_MCP_TIMEOUT_SECS` and must fit the
  job lease like it. `env` holds at most 32 literal, **non-secret** variables
  added to that server's cleared environment (names can't start with
  `METRO_`; with `METRO_SANDBOX=docker` they can't be `DOCKER_*`, `PATH`,
  `HOME` or `XDG_RUNTIME_DIR`). With docker their values reach the container
  through the docker CLI's environment, never its command line. Unknown
  fields, duplicate keys and invalid entries stop the runner at startup.
- `METRO_MCP_ARGV` keeps working as the server named `default`. Defining
  `default` in the file as well is a startup error.
- MCP servers follow the existing rules: a registered runner runs them only
  with `METRO_SANDBOX=docker`, and a dedicated runner as before. The desktop
  app's built-in runner keeps its file, `runner-config.json`, in its own data
  folder and edits it from the app; Metro sends it MCP work only while it's
  attached to exactly one Space, and runs those servers as you, unsandboxed,
  in the Space's folder. Before each MCP job the app checks that the job is
  for its sole attachment. Since Metro 0.7.5, the sole
  attachment can also be a [Chat](spaces.md#a-runner-for-your-chat).
  Skills work on every runner.
  ([Screenshot](screenshots/runner-mcp-skills.png): **Settings → Runners →
  This Computer's Runner → MCP Servers and Skills**, taken against the
  desktop's test fixtures, not a live runner.)

**Skills** use the Agent Skills layout: `<skills_dir>/<name>/SKILL.md`,
starting with YAML front matter that has `name` (equal to the folder name:
`a-z`, `0-9` and single hyphens, at most 64) and `description` (at most 1024
characters). Folders without a valid `SKILL.md`, and links, are skipped and
listed as issues. Skills are files to read: nothing in them runs.
`skill.read` reads a skill's `SKILL.md`, or another file or folder inside
the skill, with no link followed and `..` refused, at most 256 KiB.

**What the server learns.** The runner reports each server's name, status
(`configured`, `ok`, `error` or `disabled`) and the tool names from its last
listing, plus each skill's name and description, problems with the skills
folder, and whether the config file couldn't be used. An `error` or
`disabled` server carries one of Metro's fixed reasons (`start_failed`,
`initialize_failed`, `protocol_version`, `timed_out`, `exited`,
`list_failed`, `call_failed`, `invalid_output`, `stopped`, `failed`,
`sandbox_required`, `disabled`). Members of every Space the runner serves can
read the report, so it never sends an argv, an env value or anything a
server wrote: the full error goes only to the Space whose job failed, as that
job's result. The server replaces any other reason a runner sends with
`failed` or `disabled`.

**Per Space.** The Space owner turns each MCP server and skill on or off for
that Space (everything starts on); members can read the list. Agents see only
enabled ones: MCP calls name their server (`server`, omitted when only one is
enabled), and enabled skills appear as a short list with `skill_read`. A
runner from 0.6.5 or earlier reports nothing and keeps its single-server MCP tools.
`skill.read` is in the default tool list, and a one-time startup migration
adds it to every saved agent list that has `workspace.read`.
The switches are in the inspector's **Tools** tab
([screenshot](screenshots/inspector-tools.png), a dedicated runner with one
MCP server that hasn't started yet and two skills).

## Project instructions and skills

**In the source, not released** (planned for Metro 0.7.7). Besides the
runner's own skills folder, the folder a Space or Chat works in (its
[chosen folder](#chosen-folders) or default folder) can hold:

- **Project instructions:** the folder's root `AGENTS.md`. If there is no
  usable `AGENTS.md` (missing, a link, not a regular file, not UTF-8 or
  unreadable), its root `CLAUDE.md` is used instead. At most 32 KiB of the
  text is sent to the model; a longer file is cut on a character boundary
  and the model is told how much it got.
- **Project skills:** `.agents/skills/<name>/SKILL.md` in the folder, with
  the same layout, front matter, name rules and limits as the runner's
  skills above. At most 64 are listed.

> **Anyone who can write to the folder can change these.** Unlike the
> runner's skills folder, which must sit outside every folder agents can
> write, project files are inside the working folder. Space members can
> edit them through [Files](spaces.md#files), and agents through
> `workspace.write`, shell commands and background tasks. Whatever they
> write is what later runs are told. Turn them off per Space or Chat if
> that isn't what you want (below).

**How it's read.** The server asks the conversation's own runner with the
job `project.context`, under the same folder checks as every other job.
No link is followed anywhere in the path, and only regular files are
read. The answer lists the instructions (file name, text, size, whether
it was cut), the skills (name and description) and anything skipped, as
a name relative to the folder and one of Metro's fixed reasons (`link`,
`not_dir`, `not_file`, `not_utf8`, `unreadable`, `invalid_name`,
`missing_skill_file`, `invalid_front_matter`, `name_mismatch`,
`too_large`, `too_many`). It never carries file contents of skipped
entries, absolute paths or system error text. A missing `.agents` folder
just means no project skills. `skill.read` with `"source": "project"`
reads a project skill's files with the same rules as a runner skill.

**When it's read.** Only from the conversation's own runner, while it's
online and has announced `project_v1` and `folders_v1`; never from
another runner or folder. Each read waits at most 10 seconds, and the
server keeps the result in memory for 30 seconds (10 seconds after a
failure) for that runner assignment. If the runner is offline, too old,
slow or can't read the folder, the run goes ahead without project
instructions and skills, and the model is told why in one line.

**Per Space and per Chat.** Everything starts on. The Space owner can
turn off the project instructions and each project skill for that Space;
members can read the state. Your own Chat's switches are yours, in
[Settings → Personal Chat](settings.md#your-chats-runner-and-tools).
Switches are kept by name. See [Project instructions and
skills](spaces.md#project-instructions-and-skills) for what agents get
and [skill commands](messages.md#skill-commands) for `/name`.

## Chosen folders

**Since Metro 0.7.5.** A runner serves *assignments*. An
assignment is one Space, or one person's Chat. Its owner can choose the
folder its jobs run in, on every supporting runner. A dedicated runner
serves its Space only, never a Chat.

- **Where the choice is kept.** On the server, with the assignment. It
  belongs to that one runner. Replacing, detaching, revoking or deleting the
  runner deletes the choice. Rotating its token keeps it.
- **Who chooses.** The Space's owner, or the Chat's owner. Every change must
  name the current assignment revision. If the assignment changed in the
  meantime, the answer is `409` and nothing changes.
- **Who checks.** The runner. It checks the folder when you choose it and
  again before every job.
- **A failed check fails the job, with the reason.** The job never runs in
  the default folder instead.
- **No choice.** A Space uses its default folder (`METRO_WORKSPACE` for a
  dedicated runner, `spaces/<sid>/` under a registered runner's base).
  After you attach a supporting runner to Chat, it uses its own
  `spaces/<scope id>/` under `METRO_WORKSPACE` on a standalone runner or
  in the built-in runner's data folder. The runner creates it on first use,
  in the same way and with the same permissions as a Space's default.
- **Choosing or clearing** moves no files. It fails jobs in flight and ends
  the assignment's live background tasks (`runner_changed`).
- **A stale choice.** If a stored choice ever belongs to another runner, its
  jobs fail with *The folder choice is stale; choose it again.* The owner
  chooses again or clears it with **Use Default**. Only the absence of a
  stored choice means default.

A folder is allowed only if it:

- is an existing folder, given as a full path;
- isn't a link or junction. Before each job, no part of its path may have
  become one;
- isn't the top of a drive or file system, or the runner user's home folder
  itself (a folder inside home is fine);
- doesn't equal, contain or sit inside a protected folder (below);
- doesn't equal, contain or sit inside the folder of another assignment on
  the same runner;
- is inside `folder_roots`, if the operator set it;
- *in the source, not released:* has a full path without a comma, a double
  quote or a control character (such as a line break), and is valid
  UTF-8. Otherwise the refusal is `folder_unsupported`, and folder
  browsing marks such folders as not choosable. With
  `METRO_SANDBOX=docker` the runner also refuses to start any container
  for such a path, so a folder chosen earlier can't be used either.
  Rename the folder or choose another.

A standalone runner protects the folder its program is in, its config file,
its skills folder and its [task state
folder](#standalone-task-state-and-crash-recovery). A registered runner also
protects `METRO_WORKSPACE`. A dedicated runner doesn't, so a folder inside
its workspace is allowed. The desktop's built-in runner protects Metro's
data folder and its skills folder. A Chat's default lives under the
protected base, separate from every Space's folder. No assignment can
choose that default folder, a folder containing it, or a folder within it.
*In the source, not released:* with `METRO_SANDBOX=docker`, a standalone
runner also protects the docker daemon's socket locations (from
`DOCKER_HOST`, `XDG_RUNTIME_DIR` and the usual system paths), so no
chosen folder can contain the socket and expose it to containers. The
built-in runner, after opening the folder for a job, checks that what it
opened is still the folder the path names, and refuses the job if the
folder was swapped in between.

A folder check refusal has a code and a short message. The overlap refusal
doesn't name the other assignment or its path.

With `METRO_SANDBOX=docker`, the only workspace mount is the assignment's
folder, default or chosen. It is read-write for shell and background
tasks. The runner user creates the default folder; if commands need to
write there, set `METRO_SANDBOX_USER` to the runner user's `uid:gid`.
The [unsandboxed
rules](#shell-commands) don't change: the folder is where a command starts,
not a limit on what it can reach. Someone who can write to a parent of the
folder could swap it between the check and `docker run`.

### Limit the choice (`folder_roots`)

Operators can list the only folders people may choose from, in the [runner
config file](#mcp-servers-and-skills):

```json
{"folder_roots": ["/srv/projects", "/home/ann/work"]}
```

- There is no environment variable for it. `METRO_RUNNER_CONFIG` only says
  where the file is.
- A choice must equal a root or be inside one. This is checked on every job.
- Not set: any folder that passes the other checks.
- Each root must be an existing full path to a plain folder, neither equal
  to nor inside a protected folder. A root can contain a protected folder;
  choices overlapping that folder are still refused. An empty list is an
  error. A standalone runner doesn't start on a bad value; the built-in
  runner reads its `runner-config.json` for folder checks and refuses those
  jobs if the configuration can't be used.
- The limit covers chosen folders only, not the default ones. Roots are
  never reported to the server.

> **Organization runners: set `folder_roots`.** Without it, any Space owner,
> and any signed-in user for their Chat, can ask the runner to open any
> folder that passes the other checks. This can expose private files that
> the runner's user can read or change.

### Runner features and job claims

A runner says what it can do in each claim: `POST /v1/runner/claim` with
`{"runner": {"features": [...]}}`. Unknown names are ignored.

| Feature | Meaning |
| --- | --- |
| `tasks_v1` | Runs [background tasks](#background-task-operation) (since 0.7.4) |
| `files_v1` | Reports file times and checks a save against changes ([Files](spaces.md#files)) |
| `folders_v1` | Serves chosen folders and Chats |
| `chat_unsandboxed_shell` | The operator set the [waiver](#chat-on-an-organization-runner) below |
| `project_v1` | Reads [project instructions and skills](#project-instructions-and-skills): the `project.context` job and `skill.read` with `source` (in the source, not released) |

`files_v1`, `folders_v1` and `chat_unsandboxed_shell` are available since
Metro 0.7.5. A runner without `project_v1` gets no project job, and its
Spaces and Chats run without project instructions and skills.

- **Without `folders_v1`**, a claim gets no job of a Chat or of a Space with
  a chosen folder, and no folder check. Those jobs wait and then fail as
  unclaimed. Chat's tools require an update even when using the default
  folder. Choosing a folder on a runner that claimed without it gets
  `409` `runner_update_required`: *Update this runner to choose a folder.*
- **A claimed job** can carry `folder` (the chosen folder), `others` (the
  other chosen folders on this runner, for the overlap check) and
  `"scope": "chat"`. A Chat's `space_id` is a random `c-…` id that says
  nothing about the person.
- **Two folder jobs** do the choosing: `folder.check` tests one folder, and
  `folder.list` lists directories. Listing shows no files, skips links,
  stops at 2,000 entries, stays inside `folder_roots`, and marks which
  entries can be chosen.

### Chat on an organization runner

Many
people's Chats can share an organization runner's machine, and each person
approves their own commands. So the server limits what those Chats get:

| In a Chat on an organization runner | Needs |
| --- | --- |
| Shell commands, background tasks | The Docker sandbox, **or** the operator's waiver |
| MCP servers | The Docker sandbox. The waiver doesn't cover MCP |
| List, read, write, skills | No extra requirement under this rule |

The waiver is a key in that runner's config file. It's off by default:

```json
{"chat_unsandboxed_shell": true}
```

With the waiver and no Docker sandbox, a command that passes the shell
policy in anyone's Chat runs as the runner's user, with that user's access
to the machine. That can include the runner's own files and other people's
folders.

- When offering tools and again at the call, the server uses the latest
  runner report. Without a platform report, it withholds these tools.
- When the runner claims a queued job (including one already approved),
  the server checks what **that claim** advertises, not the stored report.
  If it no longer meets the rule, the job fails visibly with
  `refused at claim: …` instead of being handed out.
- A personal runner isn't affected. A standalone registered personal
  runner still needs Docker for MCP; the built-in runner follows its
  [one-attachment rule](spaces.md#a-runner-for-your-chat).

## Shell commands

`workspace.shell` runs a foreground shell command, and the agent writes
the command, at most 16 KiB with no NUL character. The runner runs
`/bin/sh -c <command>` (Windows, built-in runner only: `cmd.exe /d /s /c`)
with the Space's root as its working folder, in its own process group, with
stdin closed. The environment is cleared, then `TERM=dumb` and
`METRO_SPACE_ROOT` are set. On Unix the runner keeps `PATH`, `HOME` and
`LANG`. In Metro 0.7.3 on Windows, `USERPROFILE` replaces `HOME` and
the runner also keeps `SystemRoot`, `windir`, `ComSpec`, `PATHEXT`,
`TEMP` and `TMP`. No Metro token is passed.

For the updated allowlist, see [Windows environment](#windows-environment).

The foreground result looks like this:

```text
exit: <code | signal N>
--- stdout ---
...
[metro-runner: stdout truncated, <total> bytes total]
--- stderr ---
...
```

Each stream keeps up to 64 KiB. The truncation line appears only when a
stream was cut, and the built-in runner writes `metro-desktop` instead of
`metro-runner`. Only exit code 0 counts as success. A command that didn't
end on its own (timeout, cancellation, the runner stopping) fails, and its
result starts with a line beginning `workspace.shell: `, such as
`workspace.shell: timed out after <n>s and was killed`, followed by any
output captured until then.

**What this means for security.** Without the sandbox, a shell command runs
as the runner's user, with that user's access to the machine. That includes
other Spaces' folders on that machine, the runner's own files and the
network. The folder is where the command starts, not a limit on what it can
reach. With `METRO_SANDBOX=docker`, the command runs in the same locked-down
container as checks, with no network, and only the Space's root mounted, this
time read-write. So who may approve commands matters, and `classify` is a
model's judgement, not containment.

### Windows environment

**Since Metro 0.7.5:** On Windows, foreground commands and
background tasks keep only the following inherited variables when set:
`SystemDrive`, `SystemRoot`, `windir`, `ComSpec`, `PATHEXT`, `PATH`, `TEMP`,
`TMP`, `USERPROFILE`, `USERNAME`, `USERDOMAIN`, `HOMEDRIVE`, `HOMEPATH`,
`APPDATA`, `LOCALAPPDATA`, `ProgramData`, `ALLUSERSPROFILE`, `PUBLIC`,
`ProgramFiles`, `ProgramFiles(x86)`, `ProgramW6432`, `CommonProgramFiles`,
`CommonProgramFiles(x86)`, `CommonProgramW6432`, `COMPUTERNAME`, `OS`,
`PROCESSOR_ARCHITECTURE`, `PROCESSOR_IDENTIFIER`, `NUMBER_OF_PROCESSORS`
and `LANG`. Built-in MCP servers and the private **Use Locally** server
share this Windows allowlist. MCP servers still take their configured
non-secret variables, and the local server still keeps its existing
locale, certificate and proxy settings.

### Shell policy

The server decides for each call, before any job reaches the runner:

| Mode | Label before 0.7.4 | Settings label | What a call does |
| --- | --- | --- | --- |
| `off` | Off | Deny All | The tool fails. No job, no approval. |
| `approve` (default) | Ask every time | Ask Every Time | An approval card appears; the command runs only once someone approves it. |
| `classify` | Ask when Decisions flags it | Decisions Checks | Decisions judges the command. It runs at once only when Decisions says *safe* with probability at least 0.8; otherwise an approval card appears with the reason. |
| `allow` | Always allow | Allow All | The command runs without asking. |

Who approves is either the owner (default) or **Any Space Member**. The
owner choice is labelled **Runner Owner** for a personal runner (its
owner), **Org Admin** for an organization runner (any org admin) and
**Space Owner** for a dedicated runner. An approver must be a current
member of the Space when they decide; nobody approves from outside the
Space.

- A registered runner has one default policy and an optional override per
  attached Space (**Inherit** uses the default), under **Settings →
  Runners → Shell Commands** for that runner. Only whoever manages the
  runner reads or changes them. Overrides are dropped when the runner is
  detached or the Space deleted.
- A dedicated runner has one policy per Space, set by the Space owner
  under **Space Settings → Runner → Shell Commands**.
- Every member sees the effective policy for their Space under **Space
  settings → Runner → Shell Commands**, read-only.
- Organization runners can't use **Decisions Checks**, because
  there's no one owner whose Decisions connection would be used.
- On the desktop's built-in runner, **Allow All** takes effect only while
  it's attached to exactly one Space. Otherwise it acts as **Ask Every Time**,
  and Settings says why. Since Metro 0.7.5, a Chat counts
  toward that same one-attachment rule.

`classify` makes one Decisions call on the runner owner's Decisions
connection (for a dedicated runner, the Space owner's). It sends only the
command, the Space's name and the text of the message that started the run
(at most 4,000 characters). If that person has no usable Decisions
connection, or the call fails, the command waits for approval.

### Approvals

An approval appears in the run's room or thread as run activity, with the
command, who started the run, the runner and the reason. Eligible approvers
see **Approve** and **Deny**. It's never a message, never part of the
agent's history, and never indexed or searchable.

- The first decision wins. A later one gets `409`.
- After 10 minutes with no decision it expires. A server restart expires
  pending approvals too.
- Stopping the run, any change to the Space's runner assignment (attach,
  detach, replace, revoke, delete) or deleting the Space cancels it.
  Rotating a token doesn't.
- When nothing ran, the room shows a tool result from Metro, and the agent
  gets the same text: `workspace.shell not run: ` followed by the reason.
  The reasons are that shell is off, the command was denied (with who
  denied it), nobody approved it within 10 minutes, the approval was
  cancelled, or the person who started the run left the Space while it
  waited.
- Time spent waiting for approval, and running a shell command, doesn't
  count against the run's own time limit.

The API is in [runners.md](runners.md#shell-policy-api).

## Background task operation

**Since Metro 0.7.4.** A supporting runner reports its OS,
version or distribution when known, architecture, shell and sandbox.
The Space inspector and agent use what the runner reports, not the OS of
the app displaying it. Standalone runners run on Linux; with the Docker
sandbox the command's shell is `/bin/sh` in the Linux container. The
[built-in runner](install.md#built-in-background-tasks) is unsandboxed.

An allowed background start launches a shell in the Space's working
directory with stdin closed and no Metro credential in its environment.
It returns without waiting for a long-lived command to exit. Unlike a
foreground shell job, it isn't tied to the run, its timeout or a job
lease. The runner keeps a 1 MiB rolling buffer per task, combining stdout
and stderr, and reports a tail of up to 4 KiB. Earlier output may roll
out of the buffer. The inspector shows the tail; an enabled agent can
list tasks and request retained output, with a stored tail as fallback
when available. The normal full-output readback window ends 30 minutes
after exit; a restart or legacy report pressure can make it unavailable
sooner. After the ring expires, either runner can still hold a compact
unconfirmed end: terminal metadata and up to 4 KiB of final tail, not
the full ring. This is not an expiry deadline for the final tail.
Output and commands are visible within the Space; don't put secrets in
either.

**Network and files.** Unsandboxed tasks and foreground commands run
with the runner user's filesystem and network access, including other
Spaces' folders if that user can reach them. With `METRO_SANDBOX=docker`,
both mount only the claiming Space's root read-write and keep the other
sandbox restrictions. Since Metro 0.7.5, they mount only the
assignment's own folder, default or [chosen](#chosen-folders), including
for [a Chat](spaces.md#background-tasks-in-chat).
**Background tasks can use the Docker daemon's
default network; foreground `workspace.shell` still uses
`--network=none`.** A background task can send any data it can read
from the mounted workspace to destinations it can reach, including
external services or reachable services on the runner host or LAN.
Review the command and what it can read and contact before approving
it. Use unattended modes or member approval only if you trust the
people who can run commands with that access. A Decisions check is not
a network control. Docker failure never falls back to host execution.

**Reporting with mixed versions.** A runner that doesn't advertise task
support can't receive task starts. With negotiated paged task reports
(`tasks_paged_v1`), there is no running-task count cap; each task uses
bounded output memory, but total resource use grows with task count.
There is no wake-chain cap. Both the standalone and built-in runner
support negotiation. A legacy task-capable peer needs a complete
snapshot in a single 512 KiB report; optional tails and read answers
can be deferred, and a start can be refused if the required task entries
won't fit. Under legacy report pressure a read can return a shorter
range than requested, even for a request for the last N bytes. To keep
reading, pass the returned `to` as the next absolute byte `offset`.
Don't advance by the length of the displayed text: output cleaning can
change that length. Once paged reporting activates, neither runner
falls back to legacy snapshots if paging fails.

**Page acknowledgement is not an end receipt.** A page ACK advances
the snapshot cursor. A durable terminal receipt separately confirms
that the server stored or verified the matching end and its final tail.
Until then the runner can report the compact end and tail again, even
after a page ACK, or release the obligation when the server explicitly
orders it to forget the task. Legacy exchanges can also carry terminal
receipts; success alone doesn't count. The server returns the original
receipt only for a byte-identical replay of the most recently committed
page of the still-current authenticated paging session, without another
end or wake. It doesn't keep a receipt history. This durability is on
the server, not a guarantee that the runner will preserve unconfirmed
ends across its own restart.

**Stop and disconnects.** On Unix a normal Stop sends TERM to the
managed process group, then KILL after a five-second grace if needed.
When the shell exits, the runner also cleans up the group. A process
that leaves the group, for example by daemonizing, can escape that
cleanup. The Docker path stops the task container with a five-second
grace, then force-removes it as needed. A task report's credential
refusal (`401`) or terminal protocol refusal (`400`, `404`, `405`,
`413`, `422`) stops tasks. On the paged channel, `410` is terminal
only for an authenticated Metro supersession response marked
`Metro-Tasks-Fence: superseded`; an arbitrary `410` is retryable, as
is a transport failure. There is no supervision lease. The server
marks overdue tasks Lost after about two
minutes without reports and records the end for the agent. Remote Stop
and revocation or assignment removal take effect only when the runner
contacts the server again. While disconnected, stop a still-running
command on the runner's machine.

### Standalone task state and crash recovery

Set `METRO_RUNNER_STATE_DIR` to an **absolute**, persistently writable,
private directory outside every Space root the runner lets agents write.
If unset, a registered runner uses its workspace base (above
`spaces/<sid>/`); a dedicated runner uses `$XDG_STATE_HOME/metro-runner`
or `$HOME/.local/state/metro-runner`, not the Space root. Keep this
directory and its identity binding across restarts and container
recreates. Task starts fail closed if recovery state can't be used
safely. Recover a missing journal from the original location rather
than deleting state or pointing the runner to a fresh directory.

On restart the standalone runner only signals recorded host process
groups it can verify in the same boot and PID namespace with the
matching live leader. This recovery needs Linux pidfd group signalling
(Linux 6.9 or later); it doesn't fall back to a numeric PID or group.
It can't recover descendants whose leader is gone or processes that
left the group. A verified prior boot of the same host clears host-only
records, not Docker records. For Docker,
the runner records the immutable container ID before allowing the
command to start and uses the ID for cleanup. If recovering an ID,
it checks the task and instance labels and preserves the ID before
acting. If it can't verify ownership or confirm removal, it preserves
the unresolved record for later recovery. Keep access to the original
Docker daemon; a reboot or a failed daemon query isn't proof that a
task container is gone. Crash recovery runs when the runner restarts,
not while it's down.

## Job semantics

The server keeps the job queue in memory and never re-queues a job once it's
claimed. A job that isn't claimed within 30 s fails, and so does one that isn't
finished within the 120 s lease (see [Time limits](#time-limits)). The runner runs each job it claims once, and retries
only the result upload, with backoff. If the runner or the server dies while a
job is running, that job fails, but any side effects of the check or MCP
command may already have happened. Treat delivery as at most once, with no
guarantee of completion, and choose commands that are safe to repeat if a
person runs the action again. Stopping a run (`POST /v1/runs/{id}/stop`)
halts the agent, but a job the runner has already claimed runs until it ends
or hits its time limit.

Since 0.6.3, while a `workspace.shell` job runs, both
`metro-runner` and the desktop's built-in runner send
`POST /v1/runner/jobs/{id}/heartbeat` about every 2 seconds. Both kill the
command on `401` (credential revoked or rotated), `404` (job not found),
`409` (job not claimed) or `410` (job expired or cancelled). A network error
isn't a cancellation; the command keeps going until its timeout. Killing
the command does not undo changes it already made.

## Time limits

The server expires a claimed job **120 seconds** after a runner claims it
(server `run_timeout`; not configurable through the environment). A result that
arrives later is wasted, and the runner stays busy with the old job in the
meantime. The runner's own deadlines are therefore set to fit inside that
lease:

| Variable | Default | Meaning |
| --- | --- | --- |
| `METRO_CHECK_TIMEOUT_SECS` | `90` | Wall-clock limit for one `workspace.check` run. When it's reached, the process group (or container) is killed. |
| `METRO_MCP_TIMEOUT_SECS` | `90` | Wall-clock limit for one MCP job: starting the server, handshake, and the list or call. |
| `METRO_HTTP_TIMEOUT_SECS` | `30` | Limit for each HTTP request to the server, including the result upload |

All three settings are optional. At startup the runner refuses (exit code 2)
any configuration where `METRO_CHECK_TIMEOUT_SECS` or `METRO_MCP_TIMEOUT_SECS`
plus `METRO_HTTP_TIMEOUT_SECS` is more than 120 seconds. Lower values are always
accepted. To give a check more time, lower the HTTP timeout to match. For
example, `METRO_CHECK_TIMEOUT_SECS=110` with `METRO_HTTP_TIMEOUT_SECS=10` is
allowed.

A `workspace.shell` job has its own limit: the agent may ask for
1 to 600 seconds (default 120), the runner kills the
command at that time, and the server's lease is that time plus 60 seconds.

These limits don't cover everything:

- Removing a timed-out sandbox container (`docker rm -f`) can take up to 30
  more seconds.
- If the first result upload fails, retries continue for up to 5 minutes and
  may arrive after the lease has expired.

## Separate remote runner

Run the runner on the machine that holds the workspace, as the published
runner image or the Linux runner binary. Either needs Linux ≥ 5.6
(`openat2`). The remote runner must reach the server over `https://`, so
expose the server through a TLS reverse proxy (see [deploy.md](deploy.md)).

> **Published in [Metro 0.7.2](https://github.com/wnzn/metro/releases/tag/v0.7.2):**
> the image `ghcr.io/wnzn/metro-runner:v0.7.2` (`linux/amd64`,
> `linux/arm64`; pin the digest from the release's `IMAGES.txt`) and the
> binary archive `Metro-runner-0.7.2-linux-x64.tar.gz` with its `.sha256`
> ([deploy.md](deploy.md#release-files-and-images)). Building them yourself
> is contributor tooling ([development.md](development.md#images-and-binaries)).

For a **registered** runner, which can serve several Spaces, follow
[runners.md](runners.md#run-a-registered-runner-in-docker). The rest of this
section is about a **dedicated** runner.

Get the Space's runner token from its owner. They issue it with
`POST /v1/spaces/{sid}/runner-token`, or under **Space Settings → Runner →
Advanced: Dedicated Token → Issue Dedicated Token** in the desktop app.
Store it in a mode-600 file and send it over a private channel. Issuing a new
token rotates it, and any runner still using the old one stops getting
jobs.

### Option A: runner container, no sandbox

Put the token in a mode-600 env file, then fill in the quoted values. The
token stays out of the command line, but it's in the container's
environment, so anyone who can `docker inspect` the container can read it
([details](runners.md#1-register-the-runner-and-save-its-credential)):

```sh
TOKEN_FILE="$HOME/.config/metro-dev/space.runner-token"
( umask 077; printf 'METRO_RUNNER_TOKEN=%s\n' "$(cat "$TOKEN_FILE")" > "$TOKEN_FILE.env" )
WORKSPACE_DIR="$HOME/src/my-project"

docker run -d --name metro-runner --init --restart unless-stopped \
  --cap-drop ALL --security-opt no-new-privileges:true \
  --env-file "$TOKEN_FILE.env" \
  -e METRO_SERVER_URL='https://metro.example.com' \
  -e METRO_WORKSPACE=/workspace \
  -e METRO_CHECK_ARGV='["/bin/ls","-la"]' \
  -v "$WORKSPACE_DIR:/workspace:ro" \
  ghcr.io/wnzn/metro-runner:<tag>
```

The image's user is UID/GID 1000, so the workspace must be readable by that
user, or by a group it belongs to. Checks run inside
this container (`METRO_SANDBOX=none`). Remove `:ro` only if your check needs
to write to the workspace.

### Option B: host binary with the Docker sandbox

The Docker sandbox needs a runner that can call a Docker daemon, so run the
Linux runner from the release
(`Metro-runner-<version>-linux-x64.tar.gz`) on the host. This is also the
only way a registered runner can offer check and MCP tools. Check the
archive against its `.sha256` file (`sha256sum -c`), extract it, and start
its `run-runner`, which reads the token from the mode-600 file named by
`METRO_RUNNER_TOKEN_FILE`, never from the command line. Set `METRO_SERVER_URL` and `METRO_WORKSPACE` as above, plus
`METRO_SANDBOX=docker` and the sandbox settings below. The user that runs it
needs read access to the workspace (write access for a registered runner's
base directory) and access to the Docker daemon.

## Docker sandbox (opt-in, fails closed)

With `METRO_SANDBOX=docker`, check and MCP commands run as follows:

```text
docker run --rm --label dev.metro.runner=1 --pull=never --network=none
  --read-only --cap-drop=ALL --security-opt=no-new-privileges --ipc=none --init
  --pids-limit/--memory/--memory-swap/--cpus/--user from the settings above
  --tmpfs /tmp --mount <workspace> at /workspace, readonly --workdir /workspace
  --entrypoint <argv[0]> <image> <argv[1..]>
```

- **Digest only, never pulled.** `METRO_SANDBOX_IMAGE` must be
  `repo@sha256:<64 hex>` or `sha256:<64 hex>`. The runner rejects tags at
  startup and uses `--pull=never`, so load the image before you start it.
- **No host fallback.** If Docker or the image is unavailable, the command
  fails. It never runs on the host.
- **Read-only workspace, no network.** Only `/tmp` (tmpfs) is writable.
  The exception is `workspace.shell`: its container mounts the Space's
  root read-write and runs the image's
  `/bin/sh`, with the same other limits.
- **One Space per container.** On a registered runner, the mounted workspace
  is the claiming Space's `spaces/<sid>/` root, never the base or a sibling.
  **Since Metro 0.7.5:** a Chat mounts its own default
  `spaces/<scope id>/`. If a Space or Chat has a [chosen
  folder](#chosen-folders), only that folder is mounted instead.
- The runner refuses to mount `/`, or a workspace that contains the Docker
  socket.

From the directory containing `run-runner` in the verified, extracted
Linux release archive:

```sh
docker pull busybox:1.37
METRO_SANDBOX_IMAGE="$(docker image inspect --format '{{index .RepoDigests 0}}' busybox:1.37)"
echo "$METRO_SANDBOX_IMAGE"   # busybox@sha256:...

export METRO_SANDBOX=docker
export METRO_SANDBOX_IMAGE
export METRO_SERVER_URL='https://metro.example.com'
export METRO_RUNNER_TOKEN_FILE="$HOME/.config/metro-dev/space.runner-token"
export METRO_WORKSPACE="$HOME/src/my-project"
export METRO_CHECK_ARGV='["/bin/ls","-la"]'
./run-runner
```

Use the [prebuilt standalone Linux runner](install.md#a-standalone-runner-operators).
Choose a check that works on a read-only workspace. `/bin/ls` does. Build
tools like `cargo check` or `npm test` usually write caches, a `target/`
directory or temp files outside `/tmp`, so they fail in this sandbox unless
the image and argv redirect those writes to `/tmp`.

### Cleaning up orphaned containers

Foreground job sandbox containers are labelled `dev.metro.runner=1` and named
`metro-runner-<pid>-<n>-<random>`. When a job times out, or the runner stops on
SIGINT/SIGTERM, the runner force-removes the container. If the runner itself is
killed (SIGKILL, OOM kill, or a host crash), the `docker` client process dies
but **the container can keep running** until its command exits. The runner
doesn't clean these up at startup. Find and remove leftover containers with:

```sh
docker ps -a --filter label=dev.metro.runner=1
```

Remove only IDs you've confirmed belong to abandoned foreground jobs, and
only when no runner on that Docker host is running jobs. Since Metro 0.7.4,
the listing also includes background task containers, identified by the
`dev.metro.task` label. For those, see the separate
[durable task recovery](#standalone-task-state-and-crash-recovery) rules.

Docker reduces risk but doesn't fully isolate a command; see
[Docker security](https://docs.docker.com/engine/security/). Access to the
Docker daemon is equivalent to root on the runner host.
