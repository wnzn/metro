# In the source, not released

[Metro 0.7.3](released-0.7.3.md) is the current release. The changes
below are in the source and not in any release.

## Agents can read Metro's docs

Space agents and the Chat agent can answer questions about Metro itself
and tell you what to change when a setting or permission stops them.

- Two read-only tools, `metro_docs_find` and `metro_docs_read`, search
  and read Metro's user and operator docs, which are now built into the
  server. Every Space room and thread run and every Chat run gets them,
  outside the agent's tool allowlist. Page conversations don't.
- The docs aren't put in the prompt. The prompt only tells the agent to
  look things up instead of guessing and, when something blocks it, to
  say what to change first, where and who can change it (for example, a
  shared connection's owner), so the person can ask again once it's done.
- The tools read only the bundled docs: no messages, files or settings,
  no network and no model call. Activity shows the search or section id
  and a count, not the docs' text.

See [Metro's docs for agents](spaces.md#metros-docs-for-agents).

## Background tasks and agent commands

In a Space with a supporting runner, ask an agent to start a command that
should keep running after it replies, such as a development server or
watcher. Open **Tasks** in the inspector to see its status and recent
output. Any current Space member can stop it. A task ending can notify the
original agent, even after the original run has ended.

The Space composer shows the effective **Agent commands** mode for shell
commands and task starts. Eligible runner managers can change it there for
the whole Space. Existing approvals and running work aren't changed.

See [Background tasks](spaces.md#background-tasks),
[Agent commands](settings.md#agent-commands-and-background-tasks) and the
[operator notes](runner.md#background-task-operation).
