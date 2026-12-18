# AGENTS.md

Guidance for people and coding agents who work on Metro.

## Authorship policy (build process)

This is how the work is split while building Metro. It is **not** runtime
behaviour. Metro does not route requests to these models; at runtime it uses
whatever model `METRO_MODEL` names.

| Role | Owner |
| --- | --- |
| Orchestrator: decides scope, architecture and trade-offs; assigns and directs subagents; accepts results only once they're verified. Assigns the work in the other rows to subagents and doesn't do it itself | Any model; no specific model is required |
| UI/UX decisions: what to build, and how it should look and behave | **Opus 5.5** |
| UI/UX implementation (`apps/desktop`, including `theme/` and `src/ui/`) | By complexity: **Opus 5.5** for complex work, **Sonnet 5.5** for medium, **Sol 6.2** for the most routine tasks |
| Complex code in any layer (for example security-sensitive or tricky Rust) | **Opus 5.5** |
| General tasks (routine code, tests, fixtures, chores) | **Sol 6.2** |
| Writing (README, AGENTS.md, docs/) | **Opus 5.5** |
| Reviews | **Opus 5.5** first, then **Astra 6.2**. Work is accepted only after both reviews pass |

Every role works through OpenChamber subagents running the named model.
Nobody calls the Claude CLI directly. These are build assignments only. They
don't affect which model Metro calls at runtime.


## Layout

- `crates/`: Rust server (Axum, SQLite, Rig agent), auth, device connector,
  outbound runner and its shared extensions, desktop launcher, terminal
  client
- `tests/e2e/`: Python scripts (`smoke.py`, `threads.py` and others) and the
  web app's browser test, run against the real binaries with a local
  scripted model
- `apps/desktop`: TSX desktop app on [Native Shell (NSH)](https://nsh.dev),
  also served by the server as the web app (`src/platform.ts` gates it).
  Feature components use only semantic props. Styling lives in
  `theme/theme.json` and `src/ui/`, which must stay replaceable.
- `docs/`: user and operator docs
- `compose.yaml`, `Dockerfile`, `.github/workflows/` (`ci.yml`,
  `release*.yml`, Windows and signing workflows): local stack, CI, and
  tagged GHCR releases

## Rules

The rules describe the current source. For the published changes, see
[New in Metro 0.7.6](docs/released-0.7.6.md); for later changes, see
[In the source, not released](docs/next-source.md).

### Working on Metro

- Build what the owner asked for. Don't invent limits, caps, prerequisites
  or narrower scopes, and don't remove or merge requested choices. Write
  the request as concrete scenarios (for example, "open google.com in the
  browser") and check the design against them. If a safety limit seems
  necessary, raise it with the owner before building it and make it a
  setting with a sensible default. Reviews check that the literal
  scenarios work.
- Stay inside the files you were assigned. Don't edit another lane's files;
  report what needs to change instead.
- Never commit secrets. Generate tokens locally, and keep `.env` out of git.
- Never print, log or screenshot a token. Docs and scripts write tokens to
  mode-600 files and read them from there.
- *Demo* must stay deterministic and must never call a model.

### Access, Spaces and the organization

- Access is per **Space**. Only members see a Space or its rooms. Only the
  owner manages members and the runner token, renames and describes the
  Space, sets icons and deletes it. Outsiders and unknown ids get 404,
  non-owners get 403, and nobody can add themselves. Users are identified
  by their stable identity-provider id (`sub`, or the dev username), never
  by display name.
- **Names and icons.** Only the Space owner renames a room or thread.
  Space, room and thread icons are set only by the Space owner;
  setting a Page icon requires Page edit rights. All share one validation
  (at most 16 printable characters); explicit `null` or blank text clears
  an icon. The desktop uses one shared pick list and renderer.
- **Leaving.** Any member except the owner can leave. Leaving is the same as
  being removed, including the purge of that person's index rows and
  preferences for the Space. The owner can't leave.
- **Archive** (`/v1/archive`) is per person: Space rooms (`room`),
  Space threads (`thread`), Chat threads,
  Spaces and Pages, hidden from the archiver's own lists only; access is
  unchanged and nothing changes for others. Archive, unarchive and the list
  recheck read access (outsiders and unknown ids 404). Triggers on the same
  writes unarchive a room or thread on a new `message` or `agent` event and drop
  rows on leaving or removal and on deleting the Space, room, thread or Page
  (soft delete included).
  Opening Archive loads its list even in a visible but inactive window;
  its timed refresh runs only while the app reports that it is active.
  Sidebar and Pages list rows share a permission-filtered menu model:
  Rename… and Change Icon…, Mute / Unmute, Archive / Unarchive, then
  any item-specific actions and separated Delete… or Leave Space….
  Each Space room and each Space thread (agent-made or reply) also has
  one ⋯ menu in its header, built by `roomMenuItems` from that same model
  as the sidebar rows, so permissions and order are identical. A room
  header offers Rename…, Change Icon…, Mute / Unmute, Archive /
  Unarchive and Delete… (owner only, never the last top-level room); a
  thread header leaves out Rename… and offers Change Icon…, Mute / Unmute, Archive / Unarchive
  and Delete… (owner only).
  The More button is keyboard reachable; optional quick actions only
  show with a fine pointer and aren't focus stops on touch.
- **Deleting a Space** is permanent, owner-only and needs the Space's exact
  name typed as confirmation. One transaction removes everything of the
  Space (see [docs/spaces.md](docs/spaces.md#spaces-and-members)),
  including its pending decisions, published Pages, their versions,
  recently deleted Pages and drafts. There is no Trash recovery for a
  deleted Space. It revokes its dedicated token, detaches its runner and
  stops its runs.
- A server has one organization. Org admins are the stable user ids in
  `METRO_ORG_ADMINS`, a JSON array. There's no other admin role. Admin
  rights get no bypass in any Space, Chat, DM, Page or connection access
  check. With local accounts, admins manage the managed accounts and can
  reissue one's token, which lets them sign in and act as that person.
- The database is pinned to one identity namespace. Never assign legacy or
  foreign history to anyone.
- The **directory** lets signed-in people find others who have signed in to
  this server, by display name or exact stable id. It exposes id, display
  name and avatar; bios are for the person and their Space or DM peers.
- **DMs** are one-to-one and participant-only, with no admin bypass,
  agents, attachments, mentions, search or Chat-agent access. Hiding a DM
  hides history for the caller; when both hide all events Metro purges the
  conversation.

### Agents and prompts

- A Space has one or more **agents** (at most 16), each with a name, a
  unique `@handle`, a required one-line description, instructions, a
  picture and a tool allowlist. Exactly one is the **default**. The handle
  `agent` is reserved: only each Space's original agent may keep it, and
  `@agent` always means the generic agent, that is, the default agent or
  the classifier's pick. Only the owner manages agents; every member can
  read everything about them, instructions included. Each run records its
  agent; threads keep the agent of the run that created them; scheduled
  prompts in a Space use its default agent.
- **Tool allowlist.** It's a subset of the tools the run would get anyway;
  it never adds one. Every agent stores its list, in catalogue order as the
  API does. `default_tools` (new agents, and agents created without a list)
  holds the runner tools (`workspace.list`, `.read`, `.write`, `.shell`,
  `.check`, `.mcp_list`, `.mcp`, `skill.read`), `threads`, `web_search`,
  `web_fetch`, `space_search`, `browser` and `workspace.tasks`. One-time
  startup migrations, each guarded in `metro_meta`,
  add tools to saved lists and keep every existing entry:
  - 0.6.4: whichever of `workspace.write` and `workspace.shell` is missing,
    to every list holding all five pre-0.6.3 defaults (`workspace.list`,
    `.read`, `.check`, `.mcp_list`, `.mcp`); a list missing any of the
    five, or unreadable, is left untouched.
  - 0.7.0, in this order: both web tools to every readable list,
    then `skill.read` to every readable list holding `workspace.read`.
  - 0.7.1: `space_search` to every readable list
    (`agent_space_search_v071`).
  - 0.7.3: `browser` to every readable list
    (`agent_browser_tool_v073`). Owners can remove it after the upgrade.
  - 0.7.4: `workspace.tasks` on readable lists
    already holding `workspace.shell` (`agent_task_tools_v074`).

  Shell and browser stay gated by their own policies below.
- **Metro docs tools.** `metro_docs_find` (lexical search, at most 8
  sections with id, heading path and snippet) and `metro_docs_read` (one
  section by id, 6,000-character parts, subsection ids) are always offered
  in Space room/thread and personal Chat runs, outside the allowlist; Page
  conversations get none. They read only the docs compiled into the server
  (`crate::metro_docs`; `crates/server/build.rs` bundles every `docs/*.md`
  except its `EXCLUDED` list and older release notes, picking the newest
  `released-*.md` and marking a title ending in `(draft)` as unreleased),
  never user data, the network or a model. A
  docs-only change (except the excluded files) therefore runs the Rust and
  container CI segments. Doc text never goes into the prompt, only one
  tools note; activity reports the query or id and what the model got (a
  count or character range, or the output-limit failure).
- **System prompt.** Every run's prompt comes from one builder, as labelled
  segments in this order:
  1. a locked core: identity for the run kind, who spoke, tagged items
     (rooms and Chat), the untrusted-data rule, no credentials, honesty; in rooms the METRO_NO_REPLY rule, never
     used when someone named or replied to the agent with a question or
     request;
  2. the base prompt;
  3. agent identity and instructions (appended, never replacing the core or
     base prompt);
  4. Space context;
  5. project instructions (`project_instructions`; see Project
     instructions and skills);
  6. guidance for offered tools only;
  7. the turn's clock and key.

  Each rule is stated once. Org admins may replace the base prompt per run
  kind (room, chat, page; at most 16,384 characters, empty means Metro's
  default) through `/v1/admin/settings` and `/admin`; runs read it at
  start. The core is never editable. **Reset to Default** is offered only
  when the saved prompt differs from Metro's default, not because of an
  unsaved edit.
- **Space agents** get bounded Space, room, member and agent context;
  user-written names and descriptions are data. A run may reply, react, or
  complete with no agent message (including an empty final answer). The
  outcome stays in run activity metadata, but silence shows nothing in the
  transcript; never turn it into a chat message.
- A `reasoning_summary` event carries only the reasoning summary text a
  provider returned (bounded), never encrypted, raw or redacted reasoning
  and never text Metro made up. It's never a message, model history or
  indexed.

### Messages, addressing and steering

- **In Spaces, explicit recipients always decide who a message is
  addressed to.** A Space message falls into exactly one case:
  - **People only** (`@bob`, without an agent recipient from any source).
    It never starts agent work and is never sent to Decisions for an
    addressing or routing decision.
  - **To a named agent** (its `@handle`, Ask Agent with that agent chosen,
    or a text reply to that agent in a thread unless the sender opts out).
    That recipient bypasses classification. Deduplicate it with other
    explicit recipients. A separate generic mention still resolves
    normally. A deleted reply agent is never replaced as such: other named
    agents still run, and a separate generic request (`@agent`, Ask Agent,
    a skill) resolves normally. The sender's private notice says which
    (`reply_unavailable_note`: nobody, named agents only, the default
    agent, or classification's pick).
  - **To the generic agent** (`@agent` or Ask Agent without an agent,
    including mixed `@bob @agent`, and a skill invocation with no named or
    replied-to agent). It starts agent work, with no "was this
    for an agent?" decision. The default agent runs, unless the sender
    opted in to classification in that Space; then one Decisions Choice
    among the agents (with no "no agent" option) picks it. An unsure answer
    runs the default agent. A failed decision shows a visible error, and no
    agent runs for `@agent`.
  - **Unaddressed** (no mention, Ask Agent or agent reply target). By
    default it's ordinary conversation. Only the sender's opt-in
    classification (below) can start an agent from it.

  Use-case routing still chooses each run's answering model. The agent's
  history shows each message's author and recipients.
- The desktop sends verified Space mentions as stable IDs and validated
  text ranges. Never silently retarget an ambiguous, changed or stale
  mention; keep the original draft when send is refused. Generic `@agent`
  isn't an identity card. Don't fall back to legacy text inference on a
  server refusal. Manual Dispatch from Chat is an explicit generic request
  to the verified room or thread, with no implicit recipients from its
  text. Follow Up checks the exact destination and doesn't silently change
  it.
- **Steering.** A message that would start agent A for sender S where A is
  running a run S started from S's own message is delivered into that run
  at its next model call instead of starting another: in a Space room or
  thread, always, unless the message carries an explicit model for the
  turn; in Chat, with `delivery: "steer"` while S's turn runs in the same
  Chat thread or the main Chat, never another. Another person's message or
  one for another agent starts its own run, and people-only messages never
  reach a run. Delivery rechecks in one transaction that it's still S's
  message, S may still read the room and (Chat) the turn wasn't stopped,
  and writes a `steered` marker (never a message, history or indexed).
  Anything not delivered when the run ends starts as it would have.
  Inboxes are memory only.
- **Stop and Retry in the feed.** A Space run's activity row shows Stop
  while it works; a Stop or Retry error appears inline on that row. Only
  the run's initiator sees Retry, on a failed or cancelled room run with a
  retryable trigger message (never a task-wake run); it starts a fresh run
  with fresh routing, like Retry in the inspector's Runs tab.
- **Agent replies** are stored whole in Space rooms and threads, personal
  Chat and Chat threads, and Page conversations. A thread's result is
  mirrored whole into its parent room. Don't apply `max_event_text` to
  replies or mirrors; tool activity keeps its own limits. The desktop and
  web app show replies and thread results without folding; Page answer
  blocks and agent entries in message feeds also show the whole reply.
  The terminal also draws `agent` replies and completed `thread` mirrors
  in full. Other entries, including thread status markers, keep the display
  limit. In the app, thinking summaries and tool activity stay collapsed
  by default, and people's long messages keep their existing fold. Break
  long Markdown into views;
  show content the rich renderer can't handle as plain text instead of
  dropping it. No live HTML or remote images. If the provider reports
  that it stopped the final reply at its output limit or due to content
  filtering, keep what arrived and append a visible incomplete notice.
  Read Aloud speaks at most 4,096 characters; replies cut by older builds
  cannot be restored.
- **Forward** copies text, not recipients, attachments, reactions or
  replies; verify both ends and never dispatch an agent from a forward or
  its comment.
- **Tagged items** (`#`, [docs/messages.md](docs/messages.md#tag-items-with-)):
   a Space message may tag only that Space's
  rooms/threads, Pages and files; a personal Chat message its owner's own
  Pages and files plus Spaces and their items under the Metro in Chat
  grant; DMs nothing. People send `refs` (kind, id, UTF-8 range of `#` and
  the item's current name); the server rechecks scope and access on send
  and refuses (never retargets) a stale one. Agents tag with
  `[name](metro:<kind>/<id>)`; before storing a reply every link is
  checked against the run initiator's access and the destination's scope,
  and an invalid one becomes plain text. Tags are data, never recipients
  or access: opening one goes through the item's own access-checked route
  (name only otherwise), and images preview only through the Library's
  authenticated content route (up to 16 loaded or loading, 4 MiB each,
  rechecked every 15 seconds while active). Model history shows a person's
  tags as name, kind and id. A tagged Space in Chat counts as named by the user.
- **Reactions** never start agent work and never imply that work is
  complete.
- **Deleting a message** is permanent. Anyone may delete their own
  messages; a Space owner any message or agent reply in their Space; a
  personal Chat's owner anything in it; DMs only your own. No admin bypass;
  unreadable or unknown is 404, not allowed is 403, not a message or agent
  reply is 409. One transaction removes its reactions, attachment links,
  everyone's search vectors and covering summaries, so it never reaches a
  model again. A thread anchor (even of an empty thread) stays as a
  `deleted` tombstone, kept out of model history and the thread preamble.
  A `message_deleted` event tells readers. Deleting never starts or cancels
  a started run; a run not yet registered for it never starts. Run task
  previews are resolved from the live trigger when read (runs API, Pages,
  Metro in Chat): a deleted trigger shows no text, status kept.
- **Threads** stay one level deep and inherit Space membership and runner.
  Agent-created threads keep their original agent and connection. Anchored
  reply threads have their own limit, include the anchor in agent history
  and don't mirror to the parent.
- **Deleting a Space room or thread** is permanent and owner-only,
  after a confirmation; no admin bypass (outsiders and unknown ids 404,
  members 403, the last top-level room 409). One transaction removes the
  item's own data and, for a top-level room, the same data for all its
  agent-made and reply threads (events,
  reactions, attachment links but not library files, search vectors,
  summaries, usage, pending decisions, archive and notification rows)
  and unlinks it elsewhere: people's `#` tags of it lose their metadata
  (text unchanged), and agents' exact `metro:room` links to it outside
  code (Space, Chat and Page replies and thread results) become their
  label; then their runs stop and waiting approvals cancel. A
  `room_deleted` marker goes to the thread's parent or the surviving
  top-level rooms. Schedules targeting deleted rooms or threads fail at
  their next occurrence and notify their owners privately.
  When deleting only a thread the parent room's events stay, the anchor
  included (one already deleted and kept only as this thread's tombstone
  goes with it), and so do `thread` completions already mirrored there,
  whose text remains parent history. Never claim deletion keeps the
  thread's content from the parent's model.

### Unread and notifications

- Read positions, mutes and notification preferences are per person
  (`notify_state`, `notify_prefs`; DMs keep `dm_state.last_read`). Read
  positions only move forward and name an event of that conversation.
  Unread is others' `message` and `agent` events after it (at most 99);
  in a Space only events since the person joined, and a database upgraded
  from 0.7.0 counts its earlier history as read (`notify_baseline`, once).
  Mentions: a structured mention of the person, a reply to their message,
  or an agent reply in a run they started (`run_usage`).
- `GET /v1/notifications` serves every count in one read (never one request
  per conversation) and, after a cursor, at most 20 bounded items. Every
  read and write rechecks access (membership, DM participant, Chat owner);
  unreadable is 404. Never notify for the person's own messages, muted
  conversations (a muted Space mutes its rooms) or a conversation on screen
  while the app is in use. Leaving, removal, deleting a Space, Space room or thread
  or Chat thread, and DM purge delete the rows.
- The desktop plays its own sound (`assets/sounds/notify.wav`, generated by
  `dev/notify_sound.py`, Metro's own) and shows system notifications only
  while the app isn't in use, at most 80-character titles and 140-character
  bodies. The web app asks for browser permission only from the explicit
  **Allow Notifications** button in Settings → Notifications.

### Opt-in classification

- It decides only which agent, if any, an outgoing message is for. A person
  turns it on for their own messages **per Space**, only while they have a
  Decisions connection usable in that Space. With it off (the default),
  unaddressed text is ordinary conversation. Never classify people-only or
  explicitly named recipients.
- It's one typed Decisions Choice over the Space's agents plus "No agent"
  for an unaddressed message (without "No agent" for the generic `@agent`).
  The options are keyed internally, so model text never becomes an agent
  id. The selected run acts as the sender.
- **What it sends** for unaddressed text, to the sender's Decisions
  connection: the new text, Space and room names, Space description, the
  display names of the sender and the Space's other members (never ids),
  and up to eight preceding human or agent excerpts (400 characters each,
  2,400 in total, newest kept), each with its author's name, whether a
  person or an agent, and the names it explicitly addressed. In a reply
  thread the anchor (unless deleted) is the first excerpt, within those
  bounds and always kept. Context is only events before the message.
- **How it decides.** Lean strongly toward a useful agent, including for a
  request to the room about another person; "No agent" is for text that
  talks to another person, is only conversation about someone with no
  request for the room, or says no agent should answer. Below the
  directedness threshold or on failure, start nothing; at or above it, "No
  agent" uses the strongest agent option. Default threshold 0.35 (range
  0.2–1); stored 0.85 values were migrated once. Failure on unaddressed
  text returns an unstored `addressing_note` to the sender only, not a
  room event.
- **What it shows.** With `defer_decisions` (what the desktop sends), the
  message is stored and shown first and the decision follows; the pick is
  run activity and is never written into the stored recipients (in no
  path: the POST says `classified`). Nothing labels it "Picked by
  classifier" or "detected by Decisions"; a weak pick's fallback marker
  names no guess or score.
- **Pending work.** The pending decision is a `pending_decisions` row
  written with the message (with any explicit model choice) and claimed by
  the storing process; once made it becomes one `pending_targets` row per
  run, each claimed in the transaction that registers that run and writes
  its `started` marker, which also checks the message still exists.
  Startup claims everything left (`UPDATE ... RETURNING`) and enqueues it
  before accepting requests; only the claimant dispatches. Work rereads the
  live message after each wait and before each Decisions call, so a
  deleted message reaches no model. Deferred Decisions calls are bounded
  per server and per person and wait rather than drop; a slot is held only
  for the call.
- **Failures.** Failed pending work (any error path or panic, via a drop
  guard; a Chat turn's guard disarms only once its `started` marker is
  written) is dropped with a visible room or Chat note (Chat notes carry
  the `turn_id`); work older than an hour at recovery is noted as
  unanswered, never run. For unaddressed messages both drops are silent in
  the room (a note would reveal the opt-in). After graceful shutdown
  begins, guards drop and note nothing; the rows wait for the next start.
  A resumed choice's refusal is a generic room note.
- **One `metro-server` process per database.** There's no lock: the dev
  supervisor and desktop hand over a listening socket and overlap briefly.
  Work an overlapping older process stored is recovered at the next
  restart.
- **Sender-only notice details** are POST metadata, never a polled event,
  search result or model history. Either or both fields may be present.
  Deferred decisions hand them out once, in memory only (lost on restart,
  while the decision itself still runs), through the sender-only
  `POST .../messages/{eid}/decisions`, which rechecks membership and that
  the message still exists as the sender's message. Bind them to the
  originating authenticated sender, destination and matching transcript
  row. Don't replay them after dismissal, session reset or access loss, or
  expose private model details in a shared room. Direct Personal Chat
  failures appear in the private Chat, not as addressing notices.

### Personal Chat

- **Personal Chat is direct.** Send starts the Chat agent, including for
  attachment-only messages; no addressing classifier or marker is needed.
  **Save Note** stores the message without starting a run and overrides
  text mentions and the legacy `invoke_agent` flag. `infer_addressing`
  remains accepted for compatibility and the one-time Space migration, but
  doesn't control Chat dispatch. Use-case routing remains separate and can
  choose the answering connection.
- **Turns.** The POST returns first, with the turn's `turn_id`; the turn is
  saved as a pending decision, registered before it routes, started in
  storage order, and never started if its message was deleted. Stop works
  before it starts: it's saved in the pending row before it's acknowledged,
  so a restart doesn't start it. A person's turns run one at a time per
  conversation (the main Chat and each Chat thread have their own line;
  **Queue**, the default): the next starts when the running one there ends,
  a turn in one never holds up another, and Stop ends only the running
  one. `delivery: "steer"` steers instead (see Steering); if the running
  turn ends first, the message is queued like any other.
- Personal Chat can attach **one** of the owner's personal runners (including
  the built-in runner) or an organization runner, never a dedicated runner.
  Only the Chat owner attaches, replaces, detaches, chooses a folder or
  clears the choice (**Use Default**), guarded by assignment revision.
  Nothing attaches a runner implicitly. The main Chat and its threads share
  the assignment. With no stored choice, Chat works in its own
  `spaces/<scope id>/` under the runner's protected base, created like a
  Space's default. A stale or unusable choice fails visibly and never falls
  back. Chat jobs require `folders_v1` even with no choice. A dedicated
  runner refuses every Chat job.
  Settings → Personal Chat controls `workspace.list`, `.read`, `.write`, `.shell`,
  MCP, `skill.read` and `workspace.tasks` (on by default), and individual MCP
  servers and skills. Switches never grant unsupported tools and persist
  across detaching. Chat has no `workspace.check` or agent-thread management
  tools. Reactions, web tools and Metro in Chat delegation keep their separate
  rules.
- **`/clear`** is for the main Chat or a Chat thread, never a Space or DM.
  After confirmation it permanently deletes only that conversation's history.
  `POST /v1/chat/clear[?thread=]` is owner-only, with no admin bypass (unknown
  or someone else's thread: 404; a running, queued or pending turn there: 409).
  One transaction removes events, reactions, attachment links (not library
  files), search vectors, summaries, usage, pending decisions, task records
  and wakes. Main-Chat reply anchors remain as `deleted` tombstones while
  their threads exist; any summaries that covered those anchors are also
  removed. `chat_cleared` tells readers; it is never a message, model history,
  indexed or unread. Read positions and mutes stay.
- **Chat threads** belong to the Chat's owner alone (no admin bypass;
  unknown is 404): a new thread, or a reply thread anchored to a main-Chat
  message or reply, one level deep. Each is its own Chat-agent conversation
  with its own history, summaries, turns, Stop, Queue/Steer line and inbox;
  a reply thread's history starts with its anchor unless deleted. Only the
  owner renames one. Deleting a thread is permanent and in one transaction
  removes its events, reactions, attachment links, search vectors,
  summaries, usage, pending decisions, task records and wakes, and stops
  its turns (their later events are dropped, not logged as errors); a deleted
  anchor stays as a tombstone while its thread exists. Scheduled prompts
  target the main Chat only.
- **Metro in Chat** can read and act as the user in their eligible Spaces.
  Its switch and per-Space exclusions are the Spaces in Chat groups of
  Settings → Personal Chat (the old Metro in Chat page; `metro-chat` opens
  it). The per-account switch is on by default but gated on showing the notice,
  with per-Space exclusions and live access checks. Space content read goes
  to the model answering Chat, visible to a shared connection's owner.
  Posts go directly as the user, marked `Via Metro`, only to a Space named
  in the user's own text. Address exactly one agent: the named one, else
  the agent whose message the post replies to, else the default agent.
  Don't infer recipients from text. A schedule Metro creates may name only
  Spaces the user named. The receipt is Chat-only, never indexed or model
  history. Metro doesn't change settings or apply Page drafts. Chat stop
  doesn't stop delegated runs; only their initiators can retry eligible
  failed or cancelled runs, with fresh routing. The runs registry is
  memory-only.

### Compaction, context and usage

- **Compaction** keeps the saved transcript intact. Chat, Space rooms and
  threads can use a model-written summary as untrusted history (never DMs
  or Page conversations). Auto is per initiator, on by default at 70% of
  the estimated input budget (the whole prompt, tool schemas and history),
  and uses the run's resolved model. Manual `/compact` uses the caller's
  default Chat route or the route for the Space's default agent. No
  fallback after model failure. Summary and focus are visible to readers of
  that conversation, not indexed. A slash command starts at the beginning
  of a draft and is not a message.
- **Context breakdown** (`.../context`): any reader of a room, thread or
  their own Chat may read it. It never calls a model.
- **Usage** records per-call token counters for agent completions
  (including manual `/compact`), not prompts or credentials; a run with no
  person behind it isn't recorded. Unreported counters are null. Personal
  totals include only the caller's runs in destinations they can still
  read. A Space's owner can see its historical totals and breakdown by
  member; per-run Space usage is visible only to the owner and the
  initiator while they remain a member. Deleting a Space, Space thread or
  Chat thread removes its usage.

### Model connections

- Model connections are personal by default. A run, and the child threads
  it starts, uses the sender's own usable connections (or ones shared with
  them there), in this order: the model explicitly chosen for that turn,
  the sender's model for that agent in that Space, the sender's default
  model in that Space, then the sender's use-case routing (below) or
  default chat connection. Every step is checked when saved and again when
  used; a choice that can't be used fails the run visibly. Nothing ever
  falls back silently to the next step, to another person's connection or
  to `METRO_MODEL` after a connection fails. `METRO_MODEL` is shown as
  "Server Model (Operator)", and only to someone with no default chat
  connection.
- There are two kinds of connection, and docs must keep them apart:
  - **Device connections** (`device-*` providers) run in the user's own
    `metro-connector` on their machine, with their own vendor sign-in or
    key. The server stores only the connection id and a hash of its device
    token, and relays inference requests and results. It never receives
    the vendor credentials. A Space runner is never used for model auth.
    If the device is offline, the run fails with a clear error.
  - **Server-stored API profiles** are optional. Their keys are write-only
    through the API, encrypted at rest with the operator's master key, and
    never logged or returned. Custom base URLs must match an entry in
    `METRO_PROVIDER_ALLOWED_BASE_URLS` exactly. Only the owner can change a
    supported endpoint. Testing sends the configured key, if any, to the
    approved candidate before the save; a rejected save can't undo that
    disclosure. Don't overwrite a concurrent change or expose the endpoint
    to borrowers.
- The providers shown to users are only those the build implements.
  Server-side adapters come from the compiled Rig catalog. Don't claim a
  provider, a vendor sign-in flow or plan limits that nobody has verified,
  and never tell anyone to extract tokens or cookies from a vendor app.
- Each connection serves one **capability**: `chat` (answers and tool
  turns), `system_one` (typed decisions), `embeddings`,
  `transcription` (speech to text) or `speech` (text to speech). A
  connection is never used for a capability it wasn't set up for, and each
  capability has its own default. A person's first connection of a
  capability with a model becomes that default automatically, and deleting
  the default promotes their oldest remaining one.
- Each chat connection has its own **model list**, managed only by its
  owner. Models a provider lists are added enabled (opt-out); a refresh
  adds new ones and marks vanished ones unavailable, never deleting entries
  or the owner's names. Custom and self-hosted endpoints take manual models
  with owner-set thinking options (effort values plus the wire: `none`,
  `reasoning_effort` or `reasoning.effort`). A borrower of a shared
  connection may pick any model its owner left enabled; the owner controls
  that by disabling models.
- **Sharing is explicit and grants use, never credentials.** Only a
  connection's owner can share it, with Spaces they select or with the
  whole organization, and revoke the share. A Space share works only while
  both the owner and the borrower are members of that Space. Every use
  rechecks the grant, and work that's no longer allowed is refused. Nobody
  else ever sees its base URL, key, sign-in or device token, or gets any
  management rights. Docs and UI must say that the owner of the device or
  endpoint can see the requests that go through it and may pay for them.
  Subscription sign-ins tied to one person's account
  (`device-openai-oauth`, Sign in with ChatGPT) can't be shared; their
  owner can share a bring-your-own preset instead, which holds no
  credential, and each person then signs in with their own account. A
  preset must never switch quietly to the borrower's paid API profile.
  Accounts are never shared.
- **Use-case routing** is a separate opt-in, and it decides only which of
  a person's usable chat connections answers. It can run on any run that
  starts for that person: a named agent, `@agent`, Ask Agent, or one
  started by classification. An explicit model chosen for that turn and the
  person's per-agent and per-Space models override it, and each person can
  turn it off per Space. With routing off, the person's default chat
  connection answers. It follows the same consent, membership and sharing
  checks.

### Voice

- `transcription` and `speech` connections are server-stored (`openai-*`
  with the owner's key, `custom-*` on an exact
  `METRO_PROVIDER_ALLOWED_BASE_URLS` entry, plain HTTP included) or, since
  0.7.2, device connections
  (`device-transcription`, `device-speech`; UI "On This Computer"). They
  follow every connection rule above: personal, explicit sharing (the
  owner sees borrowers' requests), rechecked on each use, no fallback.
- Device voice connections call an OpenAI-compatible
  `/audio/transcriptions` or `/audio/speech` endpoint from the owner's
  desktop app, under the `device-openai-compatible` URL rules (https, or
  plain http to loopback only; never the operator allowlist), with an
  optional key kept on the device and manual models (optional `GET
  /models` listing). Each kind runs only its own operation. Both voice
  endpoints still relay through the server, which holds job audio or text
  in memory only while the job is open and never persists it; an offline
  device fails the request visibly. Only `transcribe` claims (a 20 MiB
  recording as base64) and `speech` results (8 MiB of MP3 as base64) get
  larger relay bounds, with their own pending-audio budget; every other
  operation keeps its limits. A failed `/models` listing is reported,
  never replaced by the approved list. Pairing needs the desktop app; the web
  app says "Available in the desktop app". Don't claim it verified until
  `docs/acceptance.md` records it.
- `POST /v1/voice/transcribe` (one recording, at most 20 MiB, a WAV at most
  10 minutes) answers text to the caller only; `POST /v1/voice/speech`
  (at most 4,096 characters) answers MP3, `no-store`. `space_id` scopes a
  Space share and requires membership. The server never stores, logs or
  indexes voice request audio or text or generated MP3s. The primary desktop
  window may stage a private MP3 for playback; a crash can leave it for
  startup cleanup. Docs and UI say the endpoint's operator receives the
  recording or text. Connection, voice and automatic reading choices are
  per person in `voice_settings`.
- Dictation puts text in the draft and never sends. One dictation and one
  reading at a time; a dictation ends, inserting nothing, when its
  conversation changes or the Settings test closes. Agent replies are read
  automatically only with the account opt-in (off by default), only newer
  than the conversation's newest event when it loaded, only in the
  conversation on screen and while `lifecycle()` is active. Automatic speech
  carries the current settings revision, checked with the opt-in before
  provider dispatch, before returning audio and again before playback.
  Manual Read Aloud does not require the opt-in.
- Recording needs confirmed server support and a configured transcription
  connection. The web app needs a secure context and browser microphone
  APIs; it uses MediaRecorder. The desktop app
  asks its launcher (NSH 0.6.1 has no microphone API), which records the
  default input with cpal through the bridge (`/v1/mic/start|stop|cancel`,
  same token and origin checks) as a 16 kHz mono WAV, in memory only, at most
  10 minutes, one at a time. Refused, missing and silent microphones are
  errors the composer shows, never an empty upload. Building `metro-desktop`
  on Linux needs `libasound2-dev`; the macOS bundle carries
  `NSMicrophoneUsageDescription`.

### Decisions, search and the library

- **Decisions** is the user-facing name of the typed decision model
  (TypeSafe's API, models such as `jev-latest`, question types `noul`,
  `choice`, `score`; spell them "Decisions" and "Noul"). Everything people
  see says Decisions; the API path `/v1/systemone`, the capability
  `system_one`, provider ids and other wire names stay. Never present a
  chat model's free-text guess as a Decisions answer.
- **Semantic search** covers only what the searcher can already read: their
  own personal Chat, and the rooms and threads of Spaces they're a member
  of now. It retrieves with embeddings, then reranks a bounded shortlist
  with a real Decisions call. Results are never labelled reranked unless a
  Decisions call ranked them. Chat's Space search also checks the Metro in
  Chat grant. Incremental message embedding reloads the bounded batch's
  live message/reply text by ID under the same lock as the scope check.
  Server dispatch and device claim check the same live scope and bounded
  IDs and text hashes before handing off the request. Stale batches
  reload once without advancing the cursor; a reloaded batch with no
  surviving inputs can still advance. The Documents & Media library is
  a separate corpus.
- **Agent search** (`crate::agent_search`) runs as the run's initiator,
  with only their own message and library indexes, and never indexes
  files.
  `space_search` covers its own Space only; Chat's `spaces_search` adds the
  personal library and granted Spaces' files (`kinds`). The grant is
  rechecked before searching and before returning, and each result again
  (readable, same Space, still allowed). Excerpts and locators only; media
  as references; each result has a `ref` in the tagged-items form
  (`metro:file/<id>`, `metro:room/<space_id>/<room_id>`). No index or model: a short note, never anyone
  else's (Chat's message part keeps its literal-text fallback). The room
  sees the query and counts, never results.
- **Documents & Media** ([docs/library.md](docs/library.md)) holds only
  files a person **explicitly uploads**, either to their personal library
  (only the uploader sees it, with no admin bypass) or to a Space they're a
  member of (only its current members see it). Metro never scans runner
  roots, workspaces or anyone's disk to fill it.
  - Every list, read, preview, download, search, index and outgoing model
    call rechecks access at that moment, so revoking membership takes
    effect on the next request, and results are filtered again before
    they're returned. Removing a member doesn't delete the Space's assets;
    it purges only that person's index rows for the Space, in the same
    transaction. Deleting a file cascades to everyone's index rows.
  - Indexing is manual, and each person has their own index. The person
    chooses the assets and the media-capable connection. Uploading, listing
    and searching never send an unindexed file anywhere. That connection
    follows the same personal, sharing and no-fallback rules as any other.
    Docs must say that whoever runs the endpoint, including a shared
    device's owner, sees the segments and bytes that are sent.
  - A text-only `/v1/embeddings` connection never stands in for media
    embedding. Neither does a filename, caption or base64-as-text. Don't
    tell anyone to point the media adapter at an unverified vLLM, llama.cpp
    or other endpoint.
  - The model is `google/embeddinggemma-2` (with a hyphen; not first-gen
    EmbeddingGemma, not Gemini Embedding 2). It takes no native PDF input,
    so pages are extracted or rendered first.
  - A result with no text excerpt is never labelled reranked by Decisions,
    because Decisions is text only. Files are opened only through an
    authenticated request that runs the access check again.
- **Scheduled prompts** (the Scheduled Prompts page; Scheduled tasks
  until 0.7.5) run once or on a recurrence, in the creator's
  personal Chat or in a Space room, dispatched by the server in an IANA
  time zone. Each occurrence is dispatched at most once, across restarts
  too. Create and update check access in their writing transaction. On
  every trigger the server rechecks the creator's membership and
  connection; a failed check fails that occurrence visibly, with no
  fallback. A scheduled prompt counts as the creator explicitly asking the
  agent (in a Space, its default agent, never classified).

### Web search and fetch

- They run on the initiator's most recently seen online web device on that
  server, never on the server itself, a runner or a borrowed connection's
  device. The computer's switch is on by default with a notice. In a Space
  each tool is in the agent allowlist by default and the owner can turn it
  off (the run is then told so); personal Chat has a separate per-account
  opt-in for both, off by default.
- Provider choices and keys stay on the computer; keys go only to their
  provider, never to Metro. The server relays job arguments and bounded
  results. A contacted provider sees applicable network and auth data and
  may receive the query or URLs; session setup can fail first. A rejected
  saved key never silently falls back to keyless for that provider.
- Activity keeps accepted queries, keywords and non-default result limits,
  or normalized URLs and focus, plus bounded summaries and attempt
  outcomes. Snippets and page text are relayed as current-run tool output,
  not stored or replayed as tool history; replies may quote them. Metro
  doesn't control vendor or model retention.
- If the initiator's devices are all offline at run start, offer no web
  tools and say so; if none is online at call time, report the tool
  failure. A scheduled prompt may answer without web data if its model is
  usable.
- **Fetch checks provenance, not DNS.** Require an HTTP(S) URL from a
  person's message available to the run or a structured search result in
  that run; a Via Metro post (history or steered) is not a person's
  message here. Reject URL userinfo, blocked IP literals and recognized local
  hostnames. Metro doesn't check target DNS or control provider redirects;
  don't describe these checks as proof a URL is public. Warn against
  submitting private or credential-bearing links.

### Agent browser

- `browser` in an agent's allowlist (or the person's Chat browser switch,
  both on by default since 0.7.3) can offer `browser_open`, `_snapshot`, `_click`, `_type`,
  `_console`, `_back`, `_forward`, `_tabs` and `_use_tab`. They run only in
  the **initiator's own desktop app**: it claims jobs with the person's session (`POST
  /v1/browser/claim`, host id random per start); never the server, a
  runner, another person's app or the web app. For public HTTPS browsing
  the desktop needs a working WebView, not a saved site.
  **Local and Private Sites** is on by default, including a one-time account
  migration (`browser_local_sites_v075`), with personal per-Space overrides.
  Recognized loopback, private and link-local addresses and local/Tailscale
  names need no saved site and follow the browser policy. With this setting
  off a private address is refused unless explicitly saved or configured,
  in which case it still asks.
  Saved sites are device-only and byte-bounded, with no count ceiling;
  legacy `METRO_BROWSER_DEV_ORIGINS` is read-only (at most 32, all or
  nothing). New hosts send `configured:
  true` for old servers, `supported` after a harmless message-bridge
  handshake, and `public_always` to advertise the new job support. The
  bridge never uses `evaluate`, even where advertised. Unsupported hosts
  count as online but get no job, showing Off with
  "This computer’s browser can’t run agent actions yet." The bridge
  injects only Metro's fixed snapshot/click/type/console scripts, adds no
  arbitrary or trusted input, takes one bounded untrusted answer per
  call, binds it to the sending view and document generation, and never
  retries a click or type whose answer was lost (`action_uncertain`).
  0.7.1 needed `evaluate`, so it can't automate stock NSH 0.6.1 Linux
  GTK/WebKitGTK; a local build of the 0.7.2 bridge drove a real page there in the
  recorded live gate (`docs/acceptance.md`); macOS and Windows stay
  unverified. An unknown-field 422 falls back to the 0.7.2 claim, then to
  `{host}` only while ready for 0.7.1; permission refusals never fall back.
  If the tool is unoffered, the model gets the reason and where to check
  (agent or Chat switch off, policy off, offline, unsupported or older
  host without sites).
  Every call, claim and result rechecks membership, the allowlist (or Chat
  opt-in) and the policy.
- **Policy is the person's own** (the browser is on their computer, so they
  alone set and approve it): `off` / `approve` (default, **Ask every
  time**; legacy `allow` also asks) / `public_always` (**Allow Always**,
  a new explicit option). A personal default plus per-Space overrides
  (`null` inherits), removed on leaving and with the Space.
  The 0.7.3 upgrade enables the personal Chat browser switch once
  (`browser_chat_default_v073`): old saved Off values cannot be
  distinguished from the old default. Later changes persist; the
  migration changes no browser policy or Space override.
  **Ask Every Time** asks per exact site, once per run and host, and
  separately per tab and run. **Allow Always** lets an enabled agent open
  public HTTPS and enabled local/private sites without asking, and use the
  person's open tabs, including signed-in tabs. What it types or opens can
  send conversation content to those sites. Private sites can include
  routers, admin consoles and development servers.
  **Allow for This Run** does not save a site. Automatic grants are
  separate from approvals; recheck policy at delivery, before automatic
  action and at its result. If the desktop can't read the policy, it asks
  for approval before opening instead, keeping existing tabs. Only a
  confirmed revocation closes affected automatic tabs, not ones the person
  approved or took over. Per-run grants expire when the run ends. A 0.7.2
  desktop can't load settings with a default of `public_always` and still
  asks per site. No security testing. A scheduled prompt can open public
  sites without asking under **Allow Always** while the app is foregrounded.
  Approvals are `browser_approval` /
  `browser_approval_resolved` run activity (never messages, history or
  indexed), answered in the app's Web tab as a relayed job within 10
  minutes; pending ones expire at restart. **Browser Settings…** on the
  card opens Settings → Agent Browser without answering it.
- Addresses: public HTTPS, or HTTP(S) on an allowed private address
  (recognized IPs and hostnames, no DNS); public HTTP, other schemes and
  userinfo are refused. The address field and `browser_open` accept bare
  addresses, adding HTTPS for public hosts and HTTP for local/private hosts
  eligible for plain HTTP. The app stops
  top-level navigations outside approved origins when NSH reports them.
  This is not network isolation: it doesn't prevent the initial request or
  restrict requests made by the page.
- The app's Web tab has a scrolling tab strip, no tab-count cap and no
  automatic eviction. An agent can open multiple tabs in a run. Opened tabs
  remain after the run. **Take Over** pauses agent actions (calls wait up to
  20 s, then fail `taken_over`).
  The first automatic page opens the inspector's Web tab.
  Fixed DOM actions check the live origin, document and snapshot in the
  same evaluation as input and optional submit. No trusted/native input,
  arbitrary evaluation tool, security testing or screenshots. Click/type
  results give no destination metadata. Manual views stay mounted across
  inspector and conversation changes and clear on disconnect.
- **Open tabs.** `browser_tabs` lists tab ID, owner, selection and permitted
  site/title metadata, never page text. Ask Every Time withholds titles of
  the person's tabs until approved; local addresses of personal tabs are
  withheld with Local and Private Sites off or unreadable settings. Activity
  shows a count, not titles. `browser_use_tab` follows policy and binds a
  tab only for the run; approving it covers that tab at that origin, never
  the origin generally. The person can Take Over, Resume or Release. The
  tab stays open on release or run end. An agent that opens a URL after
  borrowing the person's tab opens a new one instead of navigating it.
  Metro doesn't hook a lent page; its console isn't offered for that tab.
- `tool_call` shows the address, ref or the typed text's length, never the
  text; `tool_result` a summary, never page text. Page content reaches the
  model only in a `<web-data>` block, never history. Metro omits recognized
  credential field values and refuses click and type with `credential_field`.

### Pages

- **Pages** are validated Page TSX, not executable user code. Reads are as
  the viewer; Space pages see only their own Space, and personal pages have
  no admin bypass. Actions run as the clicker. Personal-page runs are
  page-only with no web tools and can't target Chat or a Space; Space
  actions are limited to that Space's top-level rooms.
- Consent from one button covers the entire page version, not just that
  button. Each click still checks the current version, access and
  destination; schedules also check the reviewed task revision as
  applicable.
- Space Page tools are opt-in per agent, run as the initiator, and return
  only room-safe data. Proposal cards are visible in the room; the draft is
  private to the initiator and applies only after they act with current
  edit rights.
- The organization limits are live through the token-authenticated
  `/v1/admin/settings` API used by `/admin`; they don't grant access to
  page data.

### Runners

- There are two kinds of runner, and they never stand in for each other:
  - A **dedicated** runner uses a Space's own runner token. That token is
    issued by the Space owner, shown once, stored only as a hash, rotated
    on reissue and revocable. It serves that one Space and nothing else.
  - A **registered** runner is named and scoped. A personal runner belongs
    to its owner. An organization runner belongs to the org and is managed
    by its admins. Its credential (`metro_rt_v2_`) follows the same rules:
    shown once, hash only, rotated on reissue, revocable.
- One runner can be attached to several Spaces, but each Space uses at most
  one runner. Only the runner's owner attaches a personal runner, and only
  to Spaces they own. Any Space owner may attach an organization runner to
  their own Space. A registered runner serves only Spaces and Chats
  explicitly attached to it. Each Space defaults to its own `spaces/<sid>/`
  root when using a registered runner. Each Chat defaults to its own
  `spaces/<scope id>/`.
- A dedicated token never serves a second Space or a Chat, and no job goes
  to a runner the assignment didn't explicitly choose. Don't add a
  server-wide runner token, a fallback Space or runner, or any implicit
  cross-assignment access.
- A standalone runner without `METRO_WORKSPACE` uses its current
  directory, and refuses `/`.
- **Space Settings** combines General, Members, Runner, Agents and Your
  Preferences. Members can read and change their own preferences; preserve
  owner-only management and the old Manage entry to Members. Runner
  attachment and dedicated token issue require an empty slot. Detach,
  revoke and rotate require the reviewed assignment revision; never retry
  unguarded. Don't show a dedicated token from an unconfirmed or
  superseded assignment. Rotation invalidates claimed work under the old
  credential and can preserve waiting work for the same runner; removing or
  replacing an assignment drops old work rather than transferring it.
  **Test Runner** posts its listing as Runner activity in the open Space
  room, not privately in Settings, and never calls a model.
- **Chosen folders.** The Space owner or Chat owner chooses the assignment's
  folder on any supporting runner (`folders_v1`), guarded by assignment
  revision. A Space or Chat without a choice uses its own default folder;
  clearing an already-default assignment returns 409 `folder_not_set`.
  The runner checks the existing absolute directory when chosen and before
  every job: no links or reparse points, filesystem roots, home itself,
  overlap with a protected path or another assignment, or escape from
  configured `folder_roots`. Unset `folder_roots` permits any otherwise-valid
  folder. A path with `,`, `"`, a control character or non-UTF-8 is
  refused (`folder_unsupported`), and every docker container start refuses
  such a path again. Under `METRO_SANDBOX=docker` the docker socket
  candidates are protected paths. The built-in runner checks that the
  folder it opened is the one the path names. Fail visibly, never fall
  back. Changing or clearing a choice moves
  no files, fails in-flight jobs and ends live tasks. Rotation preserves
  the choice; removal or replacement drops it. Only the Space owner can
  read their chosen path; members see that it is custom. A browse result or
  refusal never identifies another assignment or exposes its assigned path as such.
- **Files** lets any current Space member, or the Chat owner for their own
  Chat, list, preview and save on the assigned runner via jailed
  list/read/write. Access and assignment are rechecked before queueing and
  returning results. A UTF-8 file of at most 1 MiB opens read-only until
  Edit; binary, truncated and non-UTF-8 files aren't editable. Checked Save
  uses the opened hash (`expected_sha256`) and refuses changes with 409;
  the owner or member can choose Reload or confirm Overwrite. Older
  runners without `files_v1` refuse checked saves; don't silently overwrite.
  Preserve per-line endings, BOM and final newline; if a save goes
  unanswered, its outcome is unknown. Unsaved edits stay in memory and
  supported quit requests prompt. No model, room post, index or fallback.

#### The desktop's built-in runner

- The desktop app has a personal registered runner built in (no separate
  install, binary or terminal). It exists only after an explicit Set Up for
  the signed-in server and account (or, on the app's own local workspace
  only, the installer's marker). It keeps its credential in one mode-600
  file, starts and stops with the app, updates with it, and serves list,
  read, write, shell and skill reads, plus MCP under the rules below; never
  check. Reconnect is explicit and rotates the existing registration's
  token without changing attachments; a new registration starts
  unattached. Deleting it turns it off locally and keeps its folders. Set
  up and Reconnect mark it `built_in` on the server.
- The built-in runner imports legacy `folders.json` choices to the server
  only for matching assignments without a newer server choice, rechecking
  the attachment in the writing transaction. A failed
  import must not silently run work in the default folder.
- The desktop may offer its own eligible personal runner when creating a
  Space or for owner-selected existing Spaces. Submitting the checked
  Create Space choice or pressing Attach is the explicit action. These
  paths must use an atomic attach-if-empty check, never replace or detach
  assignments (including dedicated tokens or offline runners), and never
  fall back to a replacing route.
- The app's **Use Locally** runs a bundled local server with no token. Its
  owner-only, per-Space, read-only local tools (`workspace.list` /
  `workspace.read`) never stand in for an operator's separately installed
  runner or for the built-in runner.

#### Tools, sandbox, MCP and skills

- Sandboxing is opt-in, and `docker` mode fails closed. Check and MCP
  commands are operator-defined JSON argv and are never run through a
  shell.
- The runner creates default folders as its own user. To write there with
  the default folder permissions, set `METRO_SANDBOX_USER` to that user's
  non-root `uid:gid`. The opt-in `tests/e2e/docker_gate.py` checks isolation
  with a real Docker daemon; see the recorded scope in `docs/acceptance.md`.
- A registered runner never runs check or MCP commands as unsandboxed host
  processes, because they could read sibling Spaces' roots. They need
  `METRO_SANDBOX=docker`, which mounts only the claiming Space's root
  read-only. Dedicated runners keep their existing check and MCP
  behaviour. The built-in runner's MCP exception is below.
- `workspace.write` (one UTF-8 file, at most 1 MiB, parents created, atomic
  replace) is jailed like read: paths relative to the assignment's folder,
  no absolute path, `..` or symlink in the path. Atomic replacement doesn't
  write through a hard link. It never needs approval.
- **Runner MCP servers and skills.** Each runner has its own config file
  (`METRO_RUNNER_CONFIG`; the built-in runner's lives in its data folder)
  with named MCP servers (JSON argv, never a shell; timeouts within the job
  lease; optional literal non-secret `env`) and a skills folder
  (`<dir>/<name>/SKILL.md` with front matter `name` and `description`).
  Strict validation; the file and skills folder sit outside every folder
  agents can write. `METRO_MCP_ARGV` is the server `default`.
  - Runners report names, statuses (with one of Metro's fixed reason codes;
    the server normalizes any other), tool names and skill descriptions
    only, never argv, env values, server output, paths or other Space ids,
    since every attached Space reads the report; env values stay in the
    file. A runner that never reported keeps the old single-server MCP
    tools and no skills.
  - The Space owner turns each server and skill on or off per Space
    (default on, kept by name, never granting what the runner doesn't
    offer); members read. Runs offer only enabled ones, name the server on
    every MCP call, and recheck at call time. The skill list and server
    names appear once, in the prompt's tools segment, only when those tools
    are offered.
  - Skills are read-only (no link followed, `..` refused, size-capped),
    never executed, on every runner.
  - The built-in runner gets MCP only while it has exactly one attachment
    (like shell `allow`), unsandboxed as its user, and itself confirms that
    attachment (Space or Chat) with the server before each MCP job.
    Standalone registered runners keep the Docker rule.

#### Project instructions and skills (in the source, not released)

- The assigned folder (chosen or default) of a Space or personal Chat can
  carry **project instructions** (root `AGENTS.md`; root `CLAUDE.md` when
  `AGENTS.md` is absent or unusable) and **project skills**
  (`.agents/skills/<name>/SKILL.md`, runner-skill front matter, name rules
  and caps). Space rooms and threads and personal Chat and its threads
  only; never Pages or DMs.
- Unlike runner skills, both live inside the folder agents and members
  can write. Anyone who can write there (members through Files, agents
  through `workspace.write`, shell or tasks) can change what later runs
  are told. Docs and UI must say so.
- **Runner.** Feature `project_v1` (both runners announce it). Op
  `project.context` (args `{}`) returns instructions (`file`, `text` at
  most 32 KiB cut on a char boundary, `bytes`, `truncated`), skills and
  `skipped` (a relative name and a fixed reason code, never contents,
  absolute paths or OS errors). `skill.read` gains `source`
  (`runner` default, `project`). Same folder checks as every job; no link
  followed anywhere in the path. The server sends either only to the
  scope's own runner while it's online with `project_v1` and `folders_v1`,
  validates the answer (`project::Context::parse`) and never falls back
  to another runner or folder.
- **Fetching.** At most 10 s per fetch, memory cache per scope bound to
  the assignment (30 s; failures 10 s), shared by runs, the capabilities
  view and the skill list. On no runner, offline, old runner, timeout or
  error the run proceeds and the tools segment says why in one line
  (nothing for no runner). The context breakdown reads only the cache.
- **Prompt.** Segment `project_instructions` after Space context, framed
  once (from this folder, writable by others, follow it unless it
  conflicts with the rules above, never changes who the agent acts for,
  what it may do or its tools), text in a delimited
  `<project-instructions>` block with a truncation note when cut. Enabled
  project skills join the `skill_read` list under their own heading;
  `skill_read` is offered when the allowlist (Space) or Chat switch has
  `skill.read` and any runner or project skill is enabled. A runner skill
  wins a shared name; `source: "project"` picks the project one. Calls
  recheck the switch and the folder's list.
- **Switches.** On by default. The Space owner turns off instructions and
  each project skill per Space (kept by name, removed with the Space);
  members read. The Chat owner does the same for their Chat. No admin
  bypass. `project_instructions` and `project_skills` on
  `PATCH /v1/spaces/{sid}/capabilities` and
  `/v1/chat/runner/capabilities`; GET adds `project`
  (`instructions_enabled`, `available`, `reason` `no_runner` /
  `runner_offline` / `runner_unsupported` / `timeout` / `error`,
  `instructions` metadata, `skills` with `enabled`, `skipped`), never the
  text. At most 512 turned-off entries per Space or Chat.
- **Skill commands.** Every enabled runner and project skill is invocable
  as `/<name> [input]` in personal Chat and Space rooms and threads, never
  DMs or Pages. `/compact`, `/clear` and `/skill` stay Metro's; a skill
  with one of those names, or a project skill sharing a runner skill's
  name, is reachable only as `/skill [project:]<name>` (the list's
  `command` is then null). The message POST carries `skill: {name,
  source}`; the server rechecks it's enabled now, else 409
  `skill_unavailable` with nothing stored. Not with Save Note or Via
  Metro posts. The text is stored as typed with the skill's name and
  source on the event (`skill`), never its body. The turn it starts gets
  the SKILL.md (read through `skill.read`, within 10 s, bounded by the
  tool-output limit) in a delimited `<skill-data>` block for that turn
  only; history keeps the name. It never adds tools and works without
  `skill_read`. If the skill can't be loaded then, the run fails visibly
  before any model call (error "The {project|runner} skill /{name}
  couldn't be loaded: {reason}.", monitoring `agent/skill_unavailable`);
  the model never answers without it. Queueing works as for any message;
  a steered message whose skill can't be loaded isn't steered, and its
  own run start fails the same way.
  `GET /v1/spaces/{sid}/skills` (members) and `GET /v1/chat/skills`
  (owner) list enabled skills (`name`, `description`, `source`,
  `command`) and `project.available`/`reason`.
- Project text is never stored, indexed, written into messages, a
  recipient, or a change to access or tools.

#### Shell

- `workspace.shell` is the foreground shell tool (`/bin/sh -c`,
  Windows `cmd.exe`), in the assignment's folder, with a cleared environment (never
  a Metro token). It runs on every runner, gated by the shell policy; with
  `docker` it runs in the same container with the root mounted read-write
  and no network, without it as the runner's user in the assignment's folder.
- Windows built-in runner commands and tasks, built-in MCP and the private
  Use Locally server use the shared [Windows environment allowlist](docs/runner.md#shell-commands).
  It keeps standard Windows variables such as `SystemDrive` and `APPDATA`
  when set, never `METRO_*` credentials. Unix behavior is unchanged.
- Shell runs with the runner user's access, including other assignments'
  folders on that machine unless sandboxed. Docs must say so, and that the
  approver choice matters.
- **Shell policy**: `shell_mode` `off` / `approve` (default) / `classify` /
  `allow`, `approver` `owner` (default) / `members`. A registered runner
  has one default plus per-Space overrides (null inherits), read and
  changed only by its manager; a dedicated runner has one per Space, set by
  the Space owner. Members read the effective policy. `allow` on a built-in
  runner takes effect only with exactly one attachment (Space or Chat);
  otherwise it's `approve` with `downgraded_reason`. Organization runners can't save
  `classify`. `owner` means the personal runner's owner, any org admin, or
  the dedicated Space's owner; every Space approver must be a current
  Space member at decision time. Chat uses the runner's default policy;
  only the Chat owner approves, and `classify` uses that person's Decisions
  connection. No admin bypass.
- For a Chat on an organization runner, shell and task starts require
  Docker unless the operator sets `chat_unsandboxed_shell`. MCP always
  requires Docker. Check at offer/call and on live claim; a prior report
  or approval cannot waive the claim check. The waiver never grants MCP.
- `classify` is one Decisions Choice (`shell_risk`, keyed `safe` /
  `unsafe`) on the runner owner's Decisions connection (dedicated: the
  Space owner's; Chat: the Chat owner's), sent only the command, scope
  label and the run's trigger
  text (4,000 characters). Only `safe` at probability ≥ 0.8 runs without
  asking; anything else, including no usable connection or a failure, asks
  for approval with the reason. Never call it containment.
- Approvals are `shell_approval` and `shell_approval_resolved` run activity
  events: never messages, model history, indexed or searchable. The
  decision rechecks live access, eligibility and the assignment in one
  transaction; first decision wins (later 409). Pending ones expire after
  10 minutes or at restart, and are cancelled on stop, any assignment
  change or Space deletion, not on token rotation. Only an approved or
  allowed command reaches a runner.
- Waiting and running shell jobs don't count against the run's time limit.
  A shell job is killed on timeout (max 600 s; commands at most 16 KiB),
  stop and heartbeat `401`/`404`/`409`/`410` on both runners; on Windows a
  process started just before job-object assignment can escape (known
  limit).

#### Background tasks (Spaces since 0.7.4; Chat since 0.7.5)

- Report sanitized runner platform (OS, version or distro, architecture,
  shell and sandbox when known) for the current runner, never the
  viewer's platform. Host metadata doesn't grant tools. The agent needs
  `workspace.tasks` and the assigned runner must advertise `tasks_v1`.
  Space and eligible Chat runs get task tools (`workspace_task_start`,
  `_list`, `_output`, `_stop`). Start rechecks the same policy as foreground
  shell; list/output/stop have their own live scope and binding checks.
  Any current member can see task tails and stop Space tasks, without
  approval rights or admin bypass; only the Chat owner sees or stops
  Chat tasks. Leaving doesn't stop a person's
  tasks. A task outlives its initiating run; a run stop isn't a task stop.
- States: starting, running, stopping, exited, stopped and lost. Stop
  records intent, not proof of death. Detach/replacement/revocation
  ends old assignments' records with `runner_changed`; room/thread/Space
  deletion and Chat clearing purge task records and pending wakes for that
  conversation or scope. No
  supervision lease: transport failure leaves tasks running. Roughly two
  minutes without reports marks a task Lost on the server, not killed.
  Stop or revocation can reach it only when the runner reconnects. A
  report `401` (or terminal `400`/`404`/`405`/`413`/`422`) stops all tasks
  under the refused channel. On the paged channel only authenticated
  supersession (`410` with `Metro-Tasks-Fence: superseded`) is terminal;
  an arbitrary `410` and other retryable failures don't stop tasks.
- Task reports use outbound `/v1/runner/tasks` (legacy) or negotiated
  paged control and snapshot exchanges, fenced by runner tenure,
  instance and assignment. No legacy fallback after paging activates.
  Legacy peers must fit a complete task list in one 512 KiB report;
  don't silently omit live tasks or unacknowledged ends to make it fit.
  Bounded legacy short reads preserve the absolute start offset and
  continue at the returned `to`, not at a rendered-text length.
  Negotiated paging on either runner has no running-task count cap.
  Memory is bounded per task (1 MiB rolling output, 4 KiB tail), not
  across tasks. A page ACK advances the cursor; it doesn't prove the
  terminal outcome and final tail are durable. Retain and retry compact
  unreceipted terminal metadata and final tails after the normal
  30-minute ring expiry, until a valid durable terminal receipt or
  authoritative `forget`. Legacy success alone isn't a receipt either.
  Return the original terminal receipt without another end or wake
  only on byte-identical replay of the most recently committed page
  in the still-current authenticated paging session. There is no receipt
  history; durability is server-side.
  Docker tasks retain the sandbox limits and mount only the assignment's folder
  read-write; they have the daemon's default network and can send
  workspace data to reachable destinations (including host or LAN),
  unlike foreground `workspace.shell` which keeps `--network=none`.
  Approval and unattended-mode docs must explain that risk. Host and Docker
  recovery must not act without verified identity; preserve uncertain
  records. See [runner operation](docs/runner.md#background-task-operation)
  and [built-in limits](docs/install.md#built-in-background-tasks).
- `task_ended` belongs to the origin conversation. Ordinary completion
  wakes deliver to the still-live starting run in that conversation at
  its next model call. Otherwise durable pending wakes can batch and
  start the original agent as the starter in the origin (the Chat agent
  as the owner for Chat). Deleted agent,
  departed starter or refused wake produces a visible origin note, not
  a replacement run. No separate wake when start already returns the end
  or an agent stops the task. A late Stop notice goes only to the
  still-live stopping run, which may be in another room or thread in the
  same Space. Cross-conversation Stop delivery writes an origin receipt
  with the opaque stopping run ID, agent badge and end event ID, but no
  receiving conversation name, messages or output.
  No wake-chain cap. These activity events and receipts aren't messages,
  unread items, model history or indexed; bounded task output reaches the
  receiving run separately as untrusted data. Ended rows are listed
  for 24 hours and swept after 7 days by default (independent org settings).
  Sweeping task rows doesn't erase bounded excerpts in task activity.
- The Space room/thread composer's **Agent Commands** control changes only
  the Space mode or mode override, guards the live assignment/policy revision
  and never decides old approvals or stops running work. Only the
  dedicated Space owner, personal runner owner, or org-runner admin can
  change it, with live Space membership. Inherit clears only the mode
  override. `shell_mode_changed` activity is written only to the invoking
  room/thread; it isn't a message, unread item, history or indexed.
  Settings retain default mode and approver controls. Update warning
  counts are advisory; the server count is for runner managers only and
  unavailable isn't zero.

### Desktop and web app

- Desktop startup can show the Shell after verifying identity and
  membership, before the remembered room finishes loading. Don't show an
  old transcript before verification or let late startup work override a
  newer navigation, session or authoritative access change. Only reuse
  in-flight model reads for the same session and scope.
- The **inspector** floats over the Chat or
  a Space conversation, docked right, minimized by default to a strip of
  facts; its tabs (Context, Tools, Web, Files, Usage, Runs, Tasks as available)
  and strip facts
  are a per-device checklist. It describes the conversation the composer
  writes to, and reads nothing for it until the store has loaded (verified)
  that conversation.
  - On narrow Linux windows the open inspector replaces the transcript
    in the same window layer as the persistent browser, leaving the
    composer available. The covered transcript neither acknowledges reads
    nor suppresses notifications. Covering it stops automatic speech;
    uncovering takes a fresh baseline without replay.
  - Its width can be dragged beyond 600 points. The conversation keeps
    its reading width clear of it while that fits; otherwise the
    inspector floats over the conversation. On a wide window the Web or
    Files tab's Expand covers the transcript and Restore uncovers it,
    keeping tabs
    and documents mounted and the composer available. An expanded
    inspector covers the transcript exactly as the narrow case above
    (reads, notifications, speech, fresh baseline). Hidden pages (other
    tabs, a hidden inspector) stay laid out at size, never
    `display:none`: on Linux GTK a page resized while `display:none`
    kept its old viewport.
  - Reads: open tabs refresh on a timer. The strip reads once per
    conversation, then context after new messages (at most every 10 s) and
    run ends, usage after run ends, and the runner or web device on return
    to the app. A room reads `/v1/runs?space_id=&room_id=` for its
    active-run count on open, after event changes (at most every 5 s), on
    return and shortly (250 ms) after any run ends, so a feed's Retry
    appears at once; each such read also updates the run list the feed
    uses. It polls the full runs list only while its Runs tab is open.
    Nothing refreshes while the app isn't in use (`lifecycle()`).
  - Escape closes the checklist, then a thread pane, then the inspector.
    Compact Now is the `/compact` command without a focus and never touches
    the draft.
  - The Web tab lists searches, fetched pages and https links from loaded
    events, loads nothing until pressed, and opens pages in an incognito
    web view (nsh.json `webview`; tabs and an address bar since 0.7.1,
    see Agent browser), or in a browser tab on the web app and where none
    is available. Transparent pages have a light fallback canvas; the app
    does not restyle the document. The web view stops any navigation that
    isn't https or http on a private address as soon as it reports it and goes
    back (its first request may already be sent). It has a download listener, so per NSH's `onDownload`
    contract (not verified natively) the platform doesn't save to
    Downloads: NSH stages the file in Metro's data folder. NSH can't cancel
    the transfer, so the bytes are fetched; Metro attempts to delete the
    staged file when it finishes, fails or is cancelled, and sweeps
    leftovers at start. Closing a tab doesn't guarantee cleanup.
- **Web app**: `metro-server` serves the
  desktop app's NSH web build at `/` from `METRO_WEB_DIR` (the server image
  sets it; without it `/` still redirects to `/admin`). Same origin only,
  no CORS. Files are read once and served by exact name under a strict CSP
  (`script-src 'self' 'wasm-unsafe-eval'`, never `'unsafe-inline'`), never
  shadowing `/v1`, `/admin` or `/healthz`. It signs in only to the page's
  origin, with the same bearer token, kept in `sessionStorage`
  (`localStorage` only with "Remember on This Browser", never both),
  cleared on sign-out or refusal, never logged. The browser chose the
  origin, so there's no plain-HTTP question; plain HTTP to a host that
  isn't loopback or Tailscale shows "Not Secure". It never uses the
  launcher bridge, local files or another server: those features are
  hidden or say "Available in the desktop app" (`src/platform.ts`), never a
  control that fails. The web build carries the UI's third-party notices
  in `licenses/` (`NOTICES.txt` combines them), staged by `package.py` from
  the same list as the desktop packages; the server image also keeps them in
  `/usr/share/metro/licenses`.
- **Admin panel (`/admin`).** Its CSS tokens match the desktop theme in
  `apps/desktop/theme/theme.json`; the browser test guards both schemes.
  It follows the system scheme unless the admin selects Light or Dark.
  The choice (`metro.admin.theme`) and explicit plain-HTTP consent are
  browser-local; returning to System removes the theme choice. The
  panel never persists the token or session in browser storage or
  cookies. Titles, labels, buttons, tabs and badges use Title Case;
  descriptions stay sentences. The sticky section navigation marks the
  visible section and supports keyboard and hash links; preserve the
  panel's own section hashes but never read credentials from a URL.
  Managed-user search filters by name or stable ID, case-insensitively.
  Confirmations trap and restore focus, and a new confirmation settles
  any still-pending earlier decision as cancelled. The panel announces
  results, respects reduced motion and uses at least 44 px controls on
  narrow screens.
- **Labels and titles (whole app).** Every user-facing title, label,
  button, tab, menu item, badge and dialog title in the desktop and web app
  uses Title Case, as `/admin` does; descriptions, help text, status and error
  messages, placeholders and notices stay sentence case. Small words
  (`a`, `an`, `the`, `and`, `or`, `for`, `of`, `on`, `in`, `to`, `with`, `at`,
  `by`) stay lowercase unless first; product and technical terms keep their
  spelling (`GitHub`, `MCP`); the ellipsis in `Rename…` stays. A picker's
  placeholder is the text on its closed button, so it is a label. A status
  or message that reaches the UI through a label or title prop is wrapped
  in `sentence("…")` (`apps/desktop/src/ui/titleCase.ts`) to say so on
  purpose. Banner, inspector-note and place-title titles are notices and
  stay sentence case. Feature components keep using only semantic props.
  CI runs `apps/desktop/dev/check-settings-labels.mjs` over every
  non-test file in `apps/desktop/src` and `App.tsx`; maintain its coverage
  when adding components or label forms.
- **Settings layout.** Settings pages and Space Settings tabs
  share `SettingsPageLayout` with no page-level padding or gap overrides
  (the label rule above also applies to them).
  - Settings → You holds Profile, Model Connections, Model Choices,
    Personal Chat (`chat`; the old `metro-chat` alias opens it: Spaces in
    Chat, Allow Web Search in Personal Chat, Allow the Browser in Personal
    Chat and the Chat runner and tools), Agent Browser (`browser`; the old
    `websearch-browser` alias opens it: policy, Local and Private Sites,
    saved sites and per-Space overrides, listed only for Spaces that have
    one, plus Add Space Override), Notifications and Runners. This Computer
    (This Browser on the web) holds only Web Search and Appearance.
  - Model Choices has one footer Save and Revert for routing, summaries
    and the media model (changing or clearing an indexed media model asks
    first). Leaving Model Choices or closing Settings with unsaved changes
    asks Discard Unsaved Changes?; Space Settings asks the same on Esc, the
    backdrop, a page switch or Cancel with unsaved agent edits. An agent's
    picture is sent when the agent is saved, never on choosing it, and Done
    on a runner token not yet copied asks before discarding it.
- **Themes and code.** Settings → Appearance → Theme starts with Metro’s
  built-in theme. JSON themes are versioned, allow only keys from
  `theme/theme.json` in their groups, and layer over Metro's defaults.
  They stay in local app/browser Storage, with no theme count cap. Invalid
  changes leave the current theme intact; failed startup application
  falls back with a visible note. Dark, Light and System still apply.
  Fenced message and Page code passes the sanitized fence language to
  NSH highlighting and has Copy; the highlight palette is not a theme key.
- **Transport.** Prefer HTTPS or SSH forwarding. The desktop and `/admin`
  require informed consent before sending a token over ordinary plain HTTP;
  runner and CLI clients warn rather than prompt. Direct loopback and
  recognized Tailscale hosts can skip the question. The desktop also asks
  when the route to one of those hosts is proxied or unknown; don't
  silently exempt tailnet hosts from a user's desktop proxy. Runner and
  connector server clients reach loopback and Tailscale directly; the admin
  panel can't detect browser proxies. This doesn't relax provider URL
  rules.
- **Updates** require a verified published release and an explicit install
  action. Source and preview builds don't offer updates. Eligible managed
  Linux desktop installs update in-app; since 0.6.5, so do managed Windows
  script installs and per-user MSI installs. Older Windows script installs
  need one explicit update with the verified installer script before
  in-app updates are enabled. Portable copies stay manual; servers and
  Docker runners get notices only. Standalone runner self-update verifies
  independently; the server sends a version, never a URL or code.
  - If recovery is uncertain, keep journals, locks, database copies and any
    staged MSI intact, and stop before opening the workspace. Document the
    verified installer's read-only diagnostic where available, never an
    improvised repair.
  - The MSI helper re-verifies the exact MSI, doesn't infer success from a
    dead PID, and never automatically downgrades or restores the database.

### Docs and releases

- The docs must not claim features that aren't implemented, or results
  that nobody recorded. When code and docs disagree, fix the docs. Record
  each verification run in `docs/acceptance.md`.
- **User and operator docs use prebuilt files only:** the desktop app
  (Windows, Linux and an ad hoc signed, not notarized macOS arm64 archive,
  updated manually), the server and runner images, and the Linux runner
  binary from https://github.com/wnzn/metro. They never ask anyone to
  compile, `cargo install`, build an image locally, or run a terminal
  sidecar next to the desktop app. Source builds live only in
  [docs/development.md](docs/development.md).
- Docs point to the published release by the names and URLs recorded in
  `docs/acceptance.md`. Never present source that came after a release's
  commit as part of that release; label it "in the source, not released".
  A newer release is named in docs only once its publication is recorded
  in `docs/acceptance.md`. A deployment's own address (such as a dev LAN
  host) is never a documented default.
- **Current release: Metro 0.7.6**, stable GitHub release `v0.7.6`
  (https://github.com/wnzn/metro/releases/tag/v0.7.6, 2026-12-07T14:10:08Z),
  tag on `d2742d8` (PR #43), made by CI run 47832086402, with 22 assets,
  Sigstore-signed `SHA256SUMS` and signed GHCR images
  ([release record](docs/acceptance.md#published-metro-076-2026-12-07-github-release-v076)):
  `Metro-0.7.6-linux-x64.tar.gz`, `Metro-0.7.6-windows-x64.zip`,
  `Metro-0.7.6-windows-x64.unsigned-preview.msi`,
  `Metro-0.7.6-macos-arm64.tar.gz`, `Metro-runner-0.7.6-linux-x64.tar.gz`
  (each with `.sha256`), the installer scripts, `SHA256SUMS` with its
  Sigstore bundle, `IMAGES.txt`, and the images
  `ghcr.io/wnzn/metro-server:v0.7.6`, `ghcr.io/wnzn/metro-runner:v0.7.6`
  and `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.6` (pinned by digest).
  Windows files are **unsigned** (no Authenticode); the Apple-silicon
  archive is ad hoc signed.
- Earlier releases (0.7.5 on `1c5e82f`, 0.7.4 on `6483974`, 0.7.3 on `8b2ce30`,
  0.7.2 on `df93255`, 0.7.1 on `f2922a4`, 0.7.0 on `e048916`,
  0.6.5 on `0100465`, 0.6.4 on `ddbfe42`, 0.6.3 on
  `f5c0cf2`, 0.6.2 on `3c0e4d1`, 0.6.1 on `5384e8a`, 0.6.0 on `430c835`,
  0.5.1 on `5120c52`, 0.5.0, 0.4.0 on `1a743e5`, 0.3.2 on `d943797`) and
  their CI runs are recorded in `docs/acceptance.md`, as are the historical local gates
  (the Metro 0.2.0 local release prepublication, the Documents & media
  gate, the 403-test gate and the 0.4.0 staged gate). Don't present a
  local gate as a release result.
- Still unverified, so never claimed: native Windows by a person (keep
  unattended native Windows CI checks separate from Wine attempts),
  a GUI launch on a Mac (the 0.7.6 release install check was headless),
  real vendor accounts and sign-ins, a real commercial provider, production auth,
  pretrained `google/embeddinggemma-2` ranking quality, native audio and
  video playback and seeking, the native file picker for library uploads,
  physical microphone capture and voice playback, live agent driving of
  a native WebView on macOS or Windows, and native WebView download
  staging on each platform. On stock NSH 0.6.1 Linux GTK/WebKitGTK,
  0.7.1 is verified not to work (no `evaluate`; a container/Xvfb check
  of the 0.7.1 source, recorded in `docs/acceptance.md`); the 0.7.2
  message bridge passed a local live gate in the same container setup, not on
  physical Linux hardware.
- **Use Locally** and the other features checked in the 0.2.0 Linux
  candidate are described as verified in that local candidate, never as
  released.
- **Status:** [docs/system-one.md](docs/system-one.md) tracks each part.
  Every part is implemented: scheduled prompts
  ([docs/schedules.md](docs/schedules.md)), capabilities and sharing
  ([docs/settings.md](docs/settings.md)), classification, use-case routing
  and semantic search, all demonstrated end to end with loopback fixtures
  and scripted models. The classification and routing opt-ins are off by
  default; with them off, the default behaviour above is the only
  behaviour.
