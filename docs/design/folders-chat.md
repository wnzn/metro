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
- **The runner decides what folder is allowed; the server only stores it.**
  Only the runner can see its disk, and the disk can change after the
  choice. So the check is repeated before every job.
- **A folder belongs to one runner.** The same path means something else on
  another machine. Database triggers delete the choice when the runner
  changes, so no code path can forget. A leftover row counts as stale, never
  as "no folder", because that would run the job in the wrong place.
- **A folder change works like a runner change.** It moves the assignment's
  fence. Otherwise a task would go on working in a folder the owner just
  took away.
- **Old runners are held back at the claim.** They don't know the `folder`
  field and would run the job in the default folder.
- **The organization-runner rule (provisional) is checked at the claim too.**
  A runner can restart without Docker between the approval and the job. Only
  the claim says what is true now.
