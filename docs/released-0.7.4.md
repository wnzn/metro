# New in Metro 0.7.4

[Download Metro 0.7.4](https://github.com/wnzn/metro/releases/tag/v0.7.4)
or see [Install](install.md) and [Deploy](deploy.md). This release builds
on [Metro 0.7.3](released-0.7.3.md). See the
[release record](acceptance.md#published-metro-074-2026-12-01-github-release-v074)
for publication checks and release CI.

## Agents can read Metro's docs

Ask a Space agent or the personal Chat agent how Metro works. If a setting
or permission blocks a request, the agent can look up what needs to change,
where to change it and who can do it.

Two read-only tools, `metro_docs_find` and `metro_docs_read`, search and
read the user and operator docs bundled with the server. They are offered
in every Space room and thread run and personal Chat run, outside the
agent's tool allowlist. Page conversations don't get them. The docs aren't
put in the prompt, and the tools don't read messages, files or settings,
contact the network or call a model. Activity records the query or section
ID and what was returned (a count or character range), not the docs' text.
See [Metro's docs for agents](spaces.md#metros-docs-for-agents).

## Background tasks and Agent commands

In a Space with a supporting runner, ask an agent to start something that
should keep running after it replies, such as a development server or
watcher. Open **Tasks** in the inspector to see status and recent output.
Any current Space member can stop a task. An ordinary completion can reach
the original run at its next model call or wake the original agent in the
same conversation as the person who started it. Stopping the agent run
doesn't stop its background tasks.

The Space composer shows the effective **Agent commands** mode for
foreground commands and new task starts. Eligible runner managers can
change the mode for the whole Space from there. It doesn't decide pending
approvals or change running work. Supporting runners also report their
OS, version or distribution when known, architecture, shell and sandbox;
the inspector and agent describe the runner, not the device you're using.
See [Background tasks](spaces.md#background-tasks) and
[Agent commands](settings.md#agent-commands-and-background-tasks).

## Upgrade and runner operation

The one-time `agent_task_tools_v074` migration adds `workspace.tasks`
to readable saved agent tool lists that already include `workspace.shell`.
Other saved lists are unchanged, and new agents have the tool by default.
The tool only works with a supporting assigned runner and still follows
the Space's shell policy for task starts. Space owners can review the
allowlist in **Space settings → Agents**.

Standalone and built-in runners can negotiate paged task reports. There
is no running-task count cap with paging, but output memory is bounded
per task, not across tasks. Legacy task-capable peers still have to fit
a complete snapshot in one 512 KiB report. Once paging is active there's
no fallback to legacy reporting. A page acknowledgement only advances
the cursor. A separate durable terminal receipt confirms the stored end
and final tail; until that receipt or an explicit forget, the runner can
resend the compact end and tail after the full output buffer expires.
An exact replay of the last committed page in the current session can
return the same receipt without another end or wake. This doesn't
guarantee that a runner preserves unconfirmed ends across its own restart.

**Docker task networking is different from foreground shell.** Both
mount only the Space's working folder, but background tasks can use the
daemon's default network and send workspace data to reachable services,
including on the runner host or LAN. Foreground shell still has no
network in the Docker sandbox. Unsandboxed tasks have the runner user's
access. Review commands and what they can read or contact before approving
them or choosing unattended operation.

**There is no supervision lease.** A lost connection can leave tasks
running. After roughly two minutes without reports, the server marks
them Lost, not killed. Remote Stop or revocation can reach the runner
when it reconnects; if necessary, stop the command on the runner's machine.
Crash recovery acts only on verified processes or containers, and a host
process that leaves its group can escape group cleanup. See
[Background task operation](runner.md#background-task-operation),
[Built-in background tasks](install.md#built-in-background-tasks) and
[Updates](updates.md).

## Verification and known gaps

The [Metro docs tool checks](acceptance.md#source-only-metro-docs-tools-for-agents-2026-12-01-local)
used scripted models. The
[task checks](acceptance.md#source-only-background-tasks-and-agent-commands-2026-12-01)
covered Linux runners, the web app and the Docker network difference.
The [PR checks](acceptance.md#pr-39-ci-follow-up-2026-12-01) also covered
built-in tasks on automated native Windows. These local and PR checks
didn't use published packages. Manual native desktop task use on Linux,
Windows and macOS, macOS crash behavior, and built-in
lost-acknowledgement and restart fault injection remain unverified.
