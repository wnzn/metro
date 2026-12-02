# Design: runner folders and a runner for Chat (Metro 0.7.5)

Status: in the source, not released. This note records why it's built this
way. What it does is in [runner.md](../runner.md#chosen-folders) and
[spaces.md](../spaces.md#a-runner-for-your-chat).

- **A scope is what a runner serves:** a Space (`s-…`) or a Chat (`c-…`). Job
  queues, claims, results and task reports already worked on an id, so they
  work on both. A Chat's id is random, so it says nothing about the person.
- **A Chat isn't a hidden Space.** That would have reused more code, but an
  extra row in `spaces` would show up in every list, search, membership
  check and deletion unless each one filtered it out. Missing one would be a
  leak.
- **A Chat's row stays after detaching,** so its revision only goes up. A
  late job or report for an old attachment can never match a new one.
- **A default folder makes attaching enough.** People don't need to find
  or create a project folder just to use Chat's runner tools. Attaching is
  still explicit. With no choice the runner opens `spaces/<scope id>/`
  under its base, by the same call and with the same permissions as for a
  Space. The id is distinct from every Space's, and the base is protected,
  so no chosen path can equal, contain or sit inside the default. Docker
  only mounts the assignment's folder, not the base or its siblings.
- **The runner decides what folder is allowed; the server only stores it.**
  Only the runner can see its disk, and the disk can change after the
  choice. So the check is repeated before every job.
- **A folder belongs to one runner.** The same path means something else on
  another machine. Database triggers delete the choice when the runner
  changes, so no code path can forget. A leftover row counts as stale, never
  as "no choice", because that would run the job in the wrong place.
- **A folder change works like a runner change.** It moves the assignment's
  fence, so the server no longer accepts work from the old assignment.
  **Use Default** takes the same revision guard and moves no files.
  This isn't a guarantee that an offline runner has stopped a task.
- **Old runners are held back at the claim.** They don't know the `folder`
  field and would run the job in the default folder. Only claims advertising
  `folders_v1` can get jobs for a chosen folder or a Chat, even a Chat
  using its default. Dedicated runners serve only their Space.
- **The organization-runner rule is checked at the call and
  again at the claim.** A runner can restart without Docker between the
  approval and the job. The server uses the claim's own advertisement, not
  the last stored report: shell and task starts need Docker or the
  `chat_unsandboxed_shell` waiver; MCP needs Docker either way. If the claim
  fails that check, the job fails visibly with `refused at claim: …`.
